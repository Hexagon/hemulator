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

**Works**: Windows 95 OSR2 Setup and the desktop, Windows 3.1 in standard and 386 enhanced mode with the MS-DOS Prompt, MS-DOS 6.22, FreeDOS, a serial mouse, 16-color VGA, Super VGA, Sound Blaster 16, a gamepad as joystick, the internet through a modem or a network card, DirectX games, 3D with an emulated 3dfx Voodoo, Voodoo2 or Voodoo3, and national keyboard layouts.

The [list of operating systems](../compatibility/operating-systems.md) shows what runs on each motherboard. DOS and Windows games have not been tested systematically. If you mainly want to play games from this era, DOSBox-X, 86Box or PCem fit better today.

## What You Need

- [Hemulator](../download.md) for Windows or Linux
- For Windows 95: the `WIN95` folder from your Windows 95 CD, and an image of a Windows 95 boot floppy with `HIMEM.SYS`
- For Windows 3.1: images of your MS-DOS 6.22 and Windows 3.1 floppies

Microsoft still owns both products, so use disks and product keys that you have a license for. They are not included with Hemulator.

## Set Up the PC

1. **Open the guide**: choose **File → New PC...**.
2. **Choose Windows 3.1 or Windows 95.** The PC gets hardware that suits it, and a hard disk that is partitioned and formatted, so it is ready as C: at once.
3. **Choose what to install from**: the image of your boot floppy, or of the first MS-DOS floppy, as **Floppy A:**. For Windows 95, also choose the folder that has the `WIN95` folder in it under **Folder as D:**.
4. **Press Create and Start...** and choose where to save the PC. You get a project file (`.hemu`) and the hard disk (`.img`) beside it.

![The New PC guide with Windows 95 chosen](/img/new-pc.png)

Next time, open the PC with **File → Open Project** or from the recent files.

| | Windows 3.1 | Windows 95 | Windows 95 3D |
|---|---|---|---|
| **Processor** | 486DX2 | 486DX2 | Pentium MMX, needs a fast computer |
| **Memory** | 16 MB | 32 MB | 64 MB |
| **Video** | VGA | SVGA (Cirrus Logic GD5446) | Voodoo3 |
| **Sound card** | Sound Blaster 16 | Sound Blaster 16 | Sound Blaster 16 |
| **Modem** | Sportster 28,800 | Sportster 28,800 | Sportster 28,800 |
| **Hard disk** | 250 MB | 504 MB | 504 MB |

Everything can be changed in **View → Machine**. Choose the hardware before you install, so that Setup finds it. The picture gets the look of a PC monitor of the time; choose **None** under **View → Filters** for plain pixels.

The Voodoo3 needs a driver from 3dfx: see [Add a 3D Card](#add-a-3d-card). The hardware that we recommend for Windows 95, 98 and XP is in [Recommended PCs for Windows](recommended-windows-pcs.md).

Would you rather write the project file by hand? See [Project Files](../user/systems/pc.md#project-files).

## Install Windows 95

Setup runs from the hard disk here, so the boot floppy needs no CD-ROM driver. With an ATAPI driver and `MSCDEX` on the floppy it can also run from the CD, which you mount under **CD-ROM Drive**. If your CD is bootable, you need no boot floppy: a PC with a new hard disk starts from the CD, and from the hard disk when Setup has made that bootable. Many Windows 95 CDs are not bootable; the start screen tells you.

1. **Check drive D:**. It should be the folder that `WIN95` is in. If you did not choose it in the New PC guide, press **Folder...** next to **Hard Drive D:** under **View → Mount Points**.
2. **Check the boot floppy.** Its `CONFIG.SYS` should load `HIMEM.SYS`. Leave out `EMM386.EXE` and CD-ROM drivers.
3. **Start the PC** from the floppy, copy the files to C: and start Setup:
   ```
   md C:\WIN95
   copy D:\WIN95\*.* C:\WIN95
   C:
   cd \WIN95
   setup /is
   ```
   Windows asks for these files again when you add hardware, so it is good to have them on C:. `/is` skips the ScanDisk check at the start. On some CDs Setup has another name, such as `install` on a Swedish one.
4. **Follow Setup.** At normal speed it takes ten to fifteen minutes on a Pentium MMX, and clearly longer on a 486DX2. Choose 200% or 400% in the **Emulation** menu if your computer can keep up.
   - On the page **Analyzing Your Computer**, tick **Sound, MIDI, or Video Capture Card**. Setup then finds the Sound Blaster 16 and installs its driver. Without the tick, Windows has no sound.
   - On the page **Startup Disk**, choose **No**, or eject the boot floppy before you go on. Setup erases the floppy that it makes the startup disk on.
   - Setup does not install the modem. Do that afterwards, under [Dial Up to the Internet](#dial-up-to-the-internet).
5. **When Setup restarts the PC**, eject the floppy so that it starts from the hard disk. The first start takes several minutes and asks for a time zone and a printer; you can cancel the printer.

## Add a 3D Card

Windows 95 supports the emulated 3dfx cards with 3dfx's own drivers, which are not included. There are two ways:

- **Voodoo3**, recommended, and in the preset **Windows 95 3D**: one card for both the desktop and 3D. 3D works in a window and in full screen
- **Voodoo or Voodoo2**: a card beside the SVGA adapter. 3D works in full screen only. Choose it for games that need one of these cards

### Voodoo3

You need 3dfx's [Voodoo3 driver kit 1.02.18](https://archive.org/details/voodoo3windows9xdriverkitversion1.02.18) for Windows 95 and 98, and the setup of [DirectX 7](https://archive.org/details/7.0-directx-7). The links go to copies at the Internet Archive.

1. **Install Windows** with the **Windows 95 3D** preset.
2. **Copy the driver kit and the DirectX setup** into the folder that is [drive D:](#get-files-into-windows), while the PC is off.
3. **Check the card**: the preset has it. For a PC with another card, choose **Voodoo3** as the video adapter in **View → Machine**, and press **Apply and restart**. The choice under **3D card** is then grayed out, because the Voodoo3 is a 3D card itself.
4. **Install the driver** from drive D:, and restart Windows.
5. **Choose High Color (16 bit)** under **Control Panel → Display → Settings**. Do this after the driver is installed. 3D on this card has 16-bit color.
6. **Install DirectX 7**, and restart. Without it there is no Direct3D. Do this for Glide games too: the one Glide program that we tried crashed in the driver until DirectX 7 was installed.

Direct3D and Glide programs then use the card.

### Voodoo or Voodoo2

1. **Install Windows** with the **Windows 95 3D** preset, after you have chosen **SVGA** as the video adapter in **View → Machine**. The 3D card can be there from the start: Setup leaves it alone.
2. **Copy the driver** for Windows 95 and the DirectX setup into the folder that is [drive D:](#get-files-into-windows), while the PC is off.
3. **Start the driver wizard**:
   - *If the card was there when you installed Windows*: open **Control Panel → System → Device Manager**. Under **Other devices**, choose **PCI Multimedia Video Device** and press **Properties**, and then **Update Driver...** on the **Driver** tab.
   - *If not*: choose the card in **View → Machine → 3D card**, or with `"accelerator": "Voodoo2"` in the project file (`"Voodoo"` is the first model), and press **Apply and restart**. Windows finds a PCI Multimedia Video Device by itself.
4. **Give it the driver.** Press **Next**, then **Other Locations...**, and type the folder of the driver. If it asks for a disk, type the same folder again.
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

## Dial Up to the Internet

Hemulator has a U.S. Robotics Sportster modem, and plays the internet provider at the other end of the line. You hear the dial tone, the digits and the handshake, and then you are online. Nothing else has to be installed on your computer, and there is no real call.

| | |
|---|---|
| **Phone number** | `555-0156` (all numbers lead to the same place) |
| **User name** | `hemulator` |
| **Password** | `hemulator` |
| **DNS server** | automatic, or `10.56.0.1` if a program asks for it |
| **Modem** | on COM2 |

Choose the modem under **View → Machine → Modem**, or with `"modem": "Sportster28800"` in the project file, and press **Apply and restart**. The 28,800 model is in the lists of Windows 95. The 56K model is faster, and Windows treats it as a standard modem.

### Windows 95

1. **Install the software**, if you did not do it in Setup: open **Control Panel → Add/Remove Programs → Windows Setup → Communications**, tick **Dial-Up Networking**, and press **OK** twice. If Windows asks for a computer name and a workgroup, any names will do. Restart when it tells you to.
2. **Add TCP/IP**: open **Control Panel → Network**. The list needs *Dial-Up Adapter* and *TCP/IP*. Windows 95 often leaves out TCP/IP, and then no web page opens. Press **Add... → Protocol → Add...**, choose *Microsoft* and *TCP/IP*, press **OK** twice, and restart. If Windows then asks for a user name and password at the start, type a name and leave the password empty. It does not ask again.
3. **Install the modem**: open **Control Panel → Modems** and let Windows look for it. It finds a *Standard Modem* on COM2, which works. For the right name, press **Change...** and choose *U.S. Robotics, Inc.* and *Sportster 28800 External*. If Windows asks where you are, type any area code.
4. **Make the connection**: open **My Computer → Dial-Up Networking → Make New Connection**, and type the phone number `555-0156`. The area code can be empty.
5. **Call**: open the new connection, type the user name and password, and press **Connect**.
6. **Start Internet Explorer** with the icon **The Internet** on the desktop. The first time, a wizard for the connection may open: choose **Current**, as you already have one. Internet Explorer then looks for a start page at Microsoft that no longer exists. Press **Stop**, or **OK** if it says that it cannot open the site, and go to `http://www.hemulator/`.

To hang up, open the connection again and press **Disconnect**.

**Windows 98** waits a minute at *Logging on to network*. It looks for a Windows network, which an internet provider does not have, so it does the same [on a real PC](https://ftp.zx.net.nz/pub/archive/ftp.microsoft.com/MISC/KB/en-us/130/073.HTM). To connect at once, right-click the connection, choose **Properties → Server Types**, and clear **Log on to network**.

![The dial-up connection in Windows 95 with the user name hemulator](/img/windows-95-dial-up.png)

*Microsoft Windows 95 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

### Windows 3.1 and 3.11

Windows 3.1 has no internet software of its own. These two work:

**Internet Explorer 5 for Windows 3.1** has everything in one package, if you take the version with the *Stack and Dialer*.

1. Run its Setup and choose **Full Install**. It finds the modem on COM2 by itself.
2. Open **Connection Wizard** in the new program group and choose **Manual**. Type the phone number, user name and password from the table, let the provider assign the IP address, and type `10.56.0.1` as DNS server.
3. Open the icon with the name of the connection and press **Connect**.

**Trumpet Winsock 3.0** is for other browsers.

1. In its setup, choose **PPP**. Leave the IP address as `0.0.0.0`. Under **Dialler settings**, choose COM2 with hardware handshaking.
2. Type the user name, password and phone number under **Dialler → Profile**. The other settings can stay as they are.
3. Choose **Dialler → Login**.

![Internet Explorer 5 in Windows for Workgroups 3.11, connected through the modem](/img/windows-311-internet.png)

*Microsoft Windows for Workgroups 3.11 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

### A Better Browser for Windows 95

**Opera 9.64** from 2009 is the newest browser that we know works in Windows 95. It shows tabs, style sheets and most simple sites of today, and needs 32 MB of memory to be pleasant.

1. Get the two installers on your own computer: Microsoft's [Winsock 2 update for Windows 95](https://archive.org/details/w95ws2setup), which Opera cannot do without, and [Opera 9.64](https://archive.org/details/opera-9.64-windows).
2. Put them in a folder, and mount it as drive D: as in [Get Files into Windows](#get-files-into-windows).
3. Run the Winsock 2 update in Windows, and restart.
4. Install Opera. When it starts, it warns about an old `Msimg32.dll`. Check *Do not show this dialog again* and go on.

![Opera 9.64 in Windows 95 with the search engine Wiby](/img/windows-95-opera.png)

*Microsoft Windows 95 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

K-Meleon 1.5 "for Windows 9x" installs, but does not start in Windows 95.

### Safe Mode and Other Help from the Provider

Old browsers have known security holes, and the web of today is too heavy for a modem. The provider takes care of both, so Windows needs no firewall. These settings are under **View → Machine → Network**, below the modem, when one is connected. They work at once, also during a call:

| Setting | From the start | What it does |
|---|---|---|
| **Modem: safe mode** | on | Only web pages and pictures come through. Scripts, ActiveX, Java and downloads are stopped, and so are all programs other than browsers |
| **Modem: HTTPS helper** | on | Fetches encrypted sites for browsers that cannot |
| **Modem: smaller pictures** | on | Turns pictures into small JPEG and GIF files that load over a modem and that old browsers know |
| **Modem: simpler pages** | on | Leaves out what only new browsers understand, and style sheets and scripts over 32 KB. Internet Explorer 3 gets no style sheets, as it reads those of today wrong. Translates the characters to those of Windows |
| **Modem: reach local network** | off | Lets the emulated PC reach your own computer and your local network |

Nothing on the internet can connect to the emulated PC, whatever you choose.

**Turn safe mode off** to download files, or to use other programs such as telnet, IRC, FTP and online games. The ports for mail between servers and for shared folders in Windows stay closed.

### Which Web Sites Work?

Type the address with `http://`, not `https://`. The provider opens the encrypted site for you, and sends the page without encryption to the old browser. Simple pages work best, and those that are built by scripts stay empty. The page `http://hemulator/` has links to some that work.

Do not type passwords or card numbers there: the line between the browser and Hemulator has no encryption.

## Tips

- **Mouse**: click the screen to capture the mouse, and press **Ctrl+F10** to release it. It is a Microsoft serial mouse on COM1, which both versions of Windows find by themselves.
- **Gamepad**: it is a joystick for the PC. Calibrate it under **Control Panel → Joystick** in Windows 95.
- **Function keys** go to the emulated PC. Hold **Right Ctrl** to use Hemulator's own shortcuts.
- **Keyboard layout**: choose it in Windows Setup. In DOS, load `KEYB`, for example `KEYB SV`. See [National Keyboard Layouts](../user/controls.md#national-keyboard-layouts-pc).
- **Your changes** are written to the image of the hard disk within 2 seconds. Shut Windows down before you exit, as on a real PC. Keep a copy of the file after a successful installation.

## If Something Goes Wrong

| Problem | Try |
|---------|-----|
| Setup says that it needs a 386 or better | Check **View → Machine**: choose the motherboard **386 ISA** or later and press **Apply and restart** |
| Setup reports too little memory | Set 16 MB in the same place, and check that `HIMEM.SYS` is loaded |
| "No bootable disk" | Check that the floppy image is a boot disk, and that it is mounted as Floppy A: |
| The PC starts Setup again after the restart | Eject the floppy |
| Windows 95 halts with "Your multi-function device (Standard Dual PCI IDE Controller)", or drive C: is slow | [Turn on both IDE channels](#drive-c-became-slow-in-windows-95) |
| No modem is found | Check that a modem is chosen in **View → Machine**, and that COM2 is the port |
| Windows 98 stays at "Logging on to network" for a minute | Clear [**Log on to network**](#windows-95) in the properties of the connection |
| The modem connects, but no web page opens, not even `http://www.hemulator/` | Check that **Control Panel → Network** has [*TCP/IP*](#windows-95) |
| The modem dials without a sound | Raise the volume of Hemulator, and the **Speaker volume** in the properties of the modem in Windows |
| "403 Forbidden" with a line about safe mode | The file or page is one that safe mode stops. Turn it off under **View → Machine** if you trust the site |
| "502 Bad Gateway" in the browser | The site is down or does not exist, or your own computer has no internet connection |

### Drive C: Became Slow in Windows 95

This happens when you change the motherboard of an installed Windows 95 to **430TX (Pentium, ACPI)**. For **420ZX (486)**, see [below](#windows-95-moved-to-420zx-486). Windows 95 does not know the disk controller of the 430TX, and only uses one of its two channels. It halts once with a message about "Standard Dual PCI IDE Controller", and then uses drive C: in MS-DOS compatibility mode. Real PCs had [the same problem](https://ftp.zx.net.nz/pub/Patches/ftp.microsoft.com/MISC/KB/en-us/151/911.HTM). A new installation with this motherboard is not affected.

If you have a copy of the hard disk from before the change, the easiest way is to use it with the old motherboard. To repair Windows instead:

1. Open **Control Panel → System → Device Manager → Hard disk controllers**, and double-click **Standard Dual PCI IDE Controller**.
2. On the **Settings** tab, choose **Both IDE Channels enabled** and press **OK**. If Windows wants to restart, answer **No**.
3. Choose **Start → Run**, type `regedit`, and open `HKEY_LOCAL_MACHINE\System\CurrentControlSet\Services\VxD\IOS`. Delete the value **NoIDE**, and nothing else.
4. Restart Windows. The **Performance** tab under **Control Panel → System** no longer lists drive C:. Drive A: is still there.

### Windows 95 Moved to 420ZX (486)

The disks of this motherboard are not on the PCI bus. An installation from another motherboard looks for them there, so drive C: is slow, in MS-DOS compatibility mode. A new installation is not affected. To repair Windows:

1. Let Windows restart when it asks for it at the first start.
2. Open **Control Panel → Add New Hardware**, and let Windows look for the new hardware. It takes a few minutes.
3. Press **Finish** and restart. The **Performance** tab under **Control Panel → System** then says that the system is configured for optimal performance.

Other problems: [report them on GitHub](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml). The full list of what the PC emulator supports is in [Supported Systems](../user/systems/pc.md).

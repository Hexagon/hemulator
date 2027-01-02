# Changelog

All notable changes to Hemulator are documented here. This file is updated automatically by the release workflow.

Only regular releases are listed. The changes of a pre-release are listed under the regular release that follows it.

## [v0.0.53](https://github.com/Hexagon/hemulator/releases/tag/v0.0.53) - 2027-01-01

### What's Changed
#### New features
* Nintendo DS: twice as fast, with windows, blending and more of the 3D by @Hexagon in [#1446](https://github.com/Hexagon/hemulator/pull/1446), [#1457](https://github.com/Hexagon/hemulator/pull/1457)
* PC: the processor draws the 3D of the GeForce 3 up to four times as fast by @Hexagon in [#1451](https://github.com/Hexagon/hemulator/pull/1451), [#1453](https://github.com/Hexagon/hemulator/pull/1453)
* PC: the graphics card of your computer can draw for the GeForce 3 too, and Hemulator uses the faster one of it and the processor by @Hexagon in [#1448](https://github.com/Hexagon/hemulator/pull/1448), [#1455](https://github.com/Hexagon/hemulator/pull/1455)
#### Bug fixes
* PC: Windows 98 starts with a Voodoo3 and a Pentium II or III by @Hexagon in [#1464](https://github.com/Hexagon/hemulator/pull/1464)
* PC: Setup of Windows 98 works with the virtual CPU by @Hexagon in [#1466](https://github.com/Hexagon/hemulator/pull/1466)
* PC: Windows goes on with the virtual CPU while other programs keep your computer busy by @Hexagon in [#1450](https://github.com/Hexagon/hemulator/pull/1450)
* PC: a second PC on the virtual CPU says that it is taken by @Hexagon in [#1459](https://github.com/Hexagon/hemulator/pull/1459)
* PC: the USB controller works with the driver of Windows 98 by @Hexagon in [#1452](https://github.com/Hexagon/hemulator/pull/1452)
* PC: a second 3D program no longer gives a black screen with the GeForce 3 in Windows XP by @Hexagon in [#1460](https://github.com/Hexagon/hemulator/pull/1460)
* PC: a graphics card that stops while it draws for the PC no longer stops the PC by @Hexagon in [#1462](https://github.com/Hexagon/hemulator/pull/1462)
* Nintendo DS: games that show 3D on both screens are no longer black by @Hexagon in [#1454](https://github.com/Hexagon/hemulator/pull/1454)
* PC Engine: the timer is right just before it starts over by @Hexagon in [#1447](https://github.com/Hexagon/hemulator/pull/1447)

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.52...v0.0.53

## [v0.0.52](https://github.com/Hexagon/hemulator/releases/tag/v0.0.52) - 2027-01-01

<!-- Release notes generated using configuration in .github/release.yml at v0.0.52 -->

### What's Changed
#### New features
* Nintendo DS: 3D graphics, and more games start by @Oliodh in https://github.com/Hexagon/hemulator/pull/1337
* Display filters: 14 more screens, from the Game Boy to a worn video tape by @Oliodh in https://github.com/Hexagon/hemulator/pull/1338
* PC: the Pentium III, with SSE, and PAE for the Pentium II by @Oliodh in https://github.com/Hexagon/hemulator/pull/1340
* Starling-16: a made-up 16-bit console, as a preview by @Oliodh in https://github.com/Hexagon/hemulator/pull/1339
* PC: NVIDIA GeForce 3 graphics card, with 2D and 3D by @Oliodh in https://github.com/Hexagon/hemulator/pull/1348
* Starling-16: a real 68000 machine, with a compiler for games in Lua by @Oliodh in https://github.com/Hexagon/hemulator/pull/1349
* PC: the 440BX motherboard, with AGP and up to 1 GB of memory by @Oliodh in https://github.com/Hexagon/hemulator/pull/1352
* Starling-16: drawings behind the map, and strips for water, roads and depth by @Oliodh in https://github.com/Hexagon/hemulator/pull/1355
* PC: put files and folders in the CD-ROM drive while the PC runs by @Oliodh in https://github.com/Hexagon/hemulator/pull/1357
* Starling-16: images from the ROM and more colors in maps by @Hexagon in https://github.com/Hexagon/hemulator/pull/1360
* PC: a general interface for PCI devices that use the memory (#1266) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1358
* PC: Realtek RTL8139 network card with 100 Mbit/s (#1269) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1365
* PC: a virtual machine beside the emulator, on Windows (#1273) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1363
* PC: Ensoniq AudioPCI, a sound card for the PCI bus (#1268) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1370
* PC: send Ctrl+Alt+Delete from the emulation menu by @Hexagon in https://github.com/Hexagon/hemulator/pull/1389
* Packages: the other disks of a game, and a machine without media by @Hexagon in https://github.com/Hexagon/hemulator/pull/1398
* PC: the virtual CPU is a choice in the list of processors by @Hexagon in https://github.com/Hexagon/hemulator/pull/1403
* PC: connect the network card straight to the local network (bridge), on Linux by @Hexagon in https://github.com/Hexagon/hemulator/pull/1405
* PC: a USB controller with a USB mouse by @Hexagon in https://github.com/Hexagon/hemulator/pull/1408
* PC: AMD K6-2 processor with 3DNow! by @Oliodh in https://github.com/Hexagon/hemulator/pull/1419
* PC: 3dfx Voodoo3 as video adapter by @Hexagon in https://github.com/Hexagon/hemulator/pull/1431
* Starling-16 is a preview: games for it may need changes later by @Hexagon in https://github.com/Hexagon/hemulator/pull/1432
* PC: an option to draw the 3dfx cards with the graphics card of the computer by @Hexagon in https://github.com/Hexagon/hemulator/pull/1436
#### Bug fixes
* Nintendo DS: games do not wait forever after an error of the matrix stack by @Hexagon in https://github.com/Hexagon/hemulator/pull/1341
* PC: second disk in Windows XP, and no console window on Windows by @Oliodh in https://github.com/Hexagon/hemulator/pull/1351
* VGA: text with 512 characters shows the right ones by @Oliodh in https://github.com/Hexagon/hemulator/pull/1364
* NDS: preserve relative vertex coordinate precision by @Hexagon in https://github.com/Hexagon/hemulator/pull/1387
* PC: show warnings when virtualization is unavailable by @Hexagon in https://github.com/Hexagon/hemulator/pull/1385
* N64: letters no longer blink in Diddy Kong Racing and Doom 64 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1393
* PC: handle GeForce 3 ROM, monitor and DMA setup during Windows XP startup by @Hexagon in https://github.com/Hexagon/hemulator/pull/1383
* Fix the documentation link on the About screen by @Hexagon in https://github.com/Hexagon/hemulator/pull/1392
* PC: no `^@` at the DOS prompt after Ctrl+Alt+Delete by @Hexagon in https://github.com/Hexagon/hemulator/pull/1397
* GBA: sound without static (#1402) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1410
* Nintendo DS: the pen works in more games, and music has the right notes by @Hexagon in https://github.com/Hexagon/hemulator/pull/1416
* Nintendo DS: as loud as the other systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1422
* Voodoo3: threads keep their order in two rare cases by @Hexagon in https://github.com/Hexagon/hemulator/pull/1433
* GeForce 3: Windows XP works, with and without the virtual CPU by @Hexagon in https://github.com/Hexagon/hemulator/pull/1437
#### Documentation
* Site: download links for v0.0.51 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1343
* Update game compatibility reports by @Hexagon in https://github.com/Hexagon/hemulator/pull/1382
* README: group the systems and focus on the repository by @Hexagon in https://github.com/Hexagon/hemulator/pull/1391
* Update game compatibility reports by @Oliodh in https://github.com/Hexagon/hemulator/pull/1407
* PC: MS-DOS 6.21 on the XT and AT in the list of operating systems by @Oliodh in https://github.com/Hexagon/hemulator/pull/1412
* AGENTS.md: modules are easy to test, add and remove by @Hexagon in https://github.com/Hexagon/hemulator/pull/1414
* PC: MS-DOS 6.21 on the 386 ISA in the list of operating systems by @Oliodh in https://github.com/Hexagon/hemulator/pull/1415
* PC: Windows 98 SE on the 486 PCI in the list of operating systems by @Oliodh in https://github.com/Hexagon/hemulator/pull/1418
* PC: Windows 98 SE on the 420ZX in the list of operating systems by @Oliodh in https://github.com/Hexagon/hemulator/pull/1420
* Docs: manuals, architecture and agent instructions match the code by @Hexagon in https://github.com/Hexagon/hemulator/pull/1429
* Guide: recommended PCs for Windows XP, 98 and 95, with 3D by @Hexagon in https://github.com/Hexagon/hemulator/pull/1435
* PC: recommended hardware for each era, and the plan for 3D by @Hexagon in https://github.com/Hexagon/hemulator/pull/1438
* Guide: drivers for 3D in Windows, and Windows 98 with the Voodoo3 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1444
* Site: known limits of the PC match v0.0.52 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1445
#### Dependency updates
* Update Rust crate serde_json to v1.0.158 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1366
* chore(deps): update rust crate libc to v0.2.192 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1409

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.51...v0.0.52

## [v0.0.51](https://github.com/Hexagon/hemulator/releases/tag/v0.0.51) - 2026-12-29

<!-- Release notes generated using configuration in .github/release.yml at v0.0.51 -->

### What's Changed
#### New features
* PC: Gravis UltraSound sound card by @Oliodh in https://github.com/Hexagon/hemulator/pull/1301
* PC: Pause and SysReq keys, and the alarm of the BIOS by @Oliodh in https://github.com/Hexagon/hemulator/pull/1321
* PC: Pentium II processor by @Oliodh in https://github.com/Hexagon/hemulator/pull/1318
* NES: "Hide picture edges" setting, against blinking lines at the bottom as in Micro Machines by @Hexagon in https://github.com/Hexagon/hemulator/pull/1324
* Game Boy: cartridges of Rocket Games and Sachen by @Oliodh in https://github.com/Hexagon/hemulator/pull/1329
* Mega Drive: Virtua Racing, with the SVP in its cartridge by @Oliodh in https://github.com/Hexagon/hemulator/pull/1331
* GUI: the library is the start view, and each icon has a panel of its own by @Oliodh in https://github.com/Hexagon/hemulator/pull/1335
#### Bug fixes
* NES: run the PPU 3.2 dots per CPU cycle on PAL, fixes European Battletoads by @Hexagon in https://github.com/Hexagon/hemulator/pull/1323
* PC: dial-up works in Windows XP by @Oliodh in https://github.com/Hexagon/hemulator/pull/1317
* x86: system instructions only in ring 0, and INT3 in virtual-8086 mode by @Oliodh in https://github.com/Hexagon/hemulator/pull/1319
* Fullscreen can be left with either Ctrl key, or with Esc by @Oliodh in https://github.com/Hexagon/hemulator/pull/1316
* PC: programs that decrypt themselves with single steps start, such as Second Reality by @Oliodh in https://github.com/Hexagon/hemulator/pull/1320
* PC: the BIOS formats and verifies floppies by @Oliodh in https://github.com/Hexagon/hemulator/pull/1322
* PC: the BIOS keeps the last disk status after the check for extensions by @Hexagon in https://github.com/Hexagon/hemulator/pull/1327
* Disc games in CHD files can be opened (Saturn, PlayStation, PC Engine, PC) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1336
* More games are recognized: Atari 7800, ColecoVision and Cross Blaim by @Oliodh in https://github.com/Hexagon/hemulator/pull/1328
* N64: the races of Excitebike 64 start by @Oliodh in https://github.com/Hexagon/hemulator/pull/1332
* SNES: EarthBound, Battle Cars, Speed Racer and James Bond Jr get their graphics by @Oliodh in https://github.com/Hexagon/hemulator/pull/1333
* SNES: VRAM writes in horizontal blanking are ignored by @Oliodh in https://github.com/Hexagon/hemulator/pull/1334
#### Documentation
* Site: download links for v0.0.50 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1299

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.50...v0.0.51

## [v0.0.50](https://github.com/Hexagon/hemulator/releases/tag/v0.0.50) - 2026-12-28

<!-- Release notes generated using configuration in .github/release.yml at v0.0.50 -->

### What's Changed
#### New features
* NES: 156 mappers, arcade games, light gun, four players, Power Pad and cheat codes by @Oliodh in https://github.com/Hexagon/hemulator/pull/1286
* PC: the network settings are with their device, under a heading of their own by @Oliodh in https://github.com/Hexagon/hemulator/pull/1294
* PC: choose the speed of the processor, and a math coprocessor for the 286, 386 and 486 SX by @Oliodh in https://github.com/Hexagon/hemulator/pull/1292
* N64: homebrew runs faster, up to a third, when it often turns interrupts off and on by @Oliodh in https://github.com/Hexagon/hemulator/pull/1296
#### Bug fixes
* Linux: explain why the window does not open without a desktop by @Hexagon in https://github.com/Hexagon/hemulator/pull/1288
* PC, MSX, PC Engine: a mouse speed that fits their screens, and slow movements are not lost (the PC mouse is about half as fast at the same setting: raise the sensitivity if it is too slow) by @Oliodh in https://github.com/Hexagon/hemulator/pull/1291
* PC: the desktop of Tiny Core Linux starts on the generic PC by @Oliodh in https://github.com/Hexagon/hemulator/pull/1297
#### Documentation
* Site: download links for v0.0.49, and Windows 98 and XP in the list of operating systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1287
* Add rules for sources and licenses by @Hexagon in https://github.com/Hexagon/hemulator/pull/1293
* Docs: both network cards of the PC work in Windows 98 by @Oliodh in https://github.com/Hexagon/hemulator/pull/1298
#### Other changes
* Clean up the NES mappers and name their sources by @Hexagon in https://github.com/Hexagon/hemulator/pull/1290

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.49...v0.0.50

## [v0.0.49](https://github.com/Hexagon/hemulator/releases/tag/v0.0.49) - 2026-12-28

<!-- Release notes generated using configuration in .github/release.yml at v0.0.49 -->

### What's Changed
#### Bug fixes
* PC: show Windows XP the memory of the SVGA adapter by @Hexagon in https://github.com/Hexagon/hemulator/pull/1260
* Sound Blaster 16: the driver of Windows 98 starts by @Hexagon in https://github.com/Hexagon/hemulator/pull/1262
* PC, MSX: keep the local time in the clock by @Hexagon in https://github.com/Hexagon/hemulator/pull/1261
* PC: Windows 98 restarts without a protection error in EBIOS by @Hexagon in https://github.com/Hexagon/hemulator/pull/1285
#### Documentation
* Site: download links for v0.0.48 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1257

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.48...v0.0.49

## [v0.0.48](https://github.com/Hexagon/hemulator/releases/tag/v0.0.48) - 2026-12-28

<!-- Release notes generated using configuration in .github/release.yml at v0.0.48 -->

### What's Changed
#### New features
* PC: faster REP MOVS to display memory and x87 at full precision by @Hexagon in https://github.com/Hexagon/hemulator/pull/1210
* PC: recompiler for hot loops on registers on the 386 and later by @Hexagon in https://github.com/Hexagon/hemulator/pull/1221
* New logo with clean edges and clearer colors by @Hexagon in https://github.com/Hexagon/hemulator/pull/1224
* PC: the recompiler handles memory operands, the stack and 16-bit code faster by @Hexagon in https://github.com/Hexagon/hemulator/pull/1225
* New window with side panel, tabs, command palette and settings by @Hexagon in https://github.com/Hexagon/hemulator/pull/1227
* PC: the recompiler follows jumps and calls between blocks in native code by @Hexagon in https://github.com/Hexagon/hemulator/pull/1229
* PC: native code finds the block after a RET by itself by @Hexagon in https://github.com/Hexagon/hemulator/pull/1233
* PC: support for other BIOSes, such as SeaBIOS by @Hexagon in https://github.com/Hexagon/hemulator/pull/1235
* Light guns, trackballs, rumble, cartridge clocks, more saves and 80 more handhelds: something new for almost every system by @Oliodh in https://github.com/Hexagon/hemulator/pull/1236
* Several machines at once, each in a tab of its own by @Hexagon in https://github.com/Hexagon/hemulator/pull/1234
* PC: real motherboards, with only the parts that were made for them by @Hexagon in https://github.com/Hexagon/hemulator/pull/1240
* PC: native code for indirect jumps and calls, arithmetic to memory and shifts by @Hexagon in https://github.com/Hexagon/hemulator/pull/1238
* Library with the user's games, and a guide for a new machine by @Hexagon in https://github.com/Hexagon/hemulator/pull/1241
* Inspector beside the picture, with a denser log, memory and registers by @Hexagon in https://github.com/Hexagon/hemulator/pull/1245
* PC: a 486 motherboard with the chipset of the 486 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1248
* Use the window with the keyboard and in the size you want, and pictures in the manual by @Hexagon in https://github.com/Hexagon/hemulator/pull/1249
* PC: native code keeps registers and flags in host registers within a block by @Hexagon in https://github.com/Hexagon/hemulator/pull/1251
#### Bug fixes
* PC: a new PC starts from a bootable CD, and Esc stops at the start screen by @Hexagon in https://github.com/Hexagon/hemulator/pull/1247
* PC: Windows 98 shows Setup instead of a striped startup picture by @Hexagon in https://github.com/Hexagon/hemulator/pull/1254
* PC: Windows for Workgroups 3.11 starts with DISPLAY.SYS (code pages) by @Hexagon in https://github.com/Hexagon/hemulator/pull/1255
#### Documentation
* Docs: review of the documentation, site and agent instructions by @Hexagon in https://github.com/Hexagon/hemulator/pull/1213
* Site: list the operating systems that run on each PC type by @Hexagon in https://github.com/Hexagon/hemulator/pull/1211
* Site: Windows for Workgroups 3.11 runs on the motherboard 486 PCI by @Hexagon in https://github.com/Hexagon/hemulator/pull/1250
* Site: Windows 95 runs with sound and modem on the motherboard 486 PCI by @Hexagon in https://github.com/Hexagon/hemulator/pull/1252
#### Dependency updates
* chore(deps): update rust crate lz4_flex to v1.0.1 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1223
* chore(deps): update rust crate flate2 to v1.2.0 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1232

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.47...v0.0.48

## [v0.0.47](https://github.com/Hexagon/hemulator/releases/tag/v0.0.47) - 2026-12-27

<!-- Release notes generated using configuration in .github/release.yml at v0.0.47 -->

### What's Changed
#### New features
* PC Engine: CD-ROM² games with system cards, ADPCM sound, CD audio and the Arcade Card by @Hexagon in https://github.com/Hexagon/hemulator/pull/1177
* PC: hard disks up to 127 GB, with FAT32 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1182
* PC: programs that keep data next to their code run faster, and so does drawing to VGA memory by @Hexagon in https://github.com/Hexagon/hemulator/pull/1186
* PC: NE2000 network card behind a built-in router by @Hexagon in https://github.com/Hexagon/hemulator/pull/1179
* PC Engine: fifth player, mouse, Memory Base 128 and Inspector tabs by @Hexagon in https://github.com/Hexagon/hemulator/pull/1189
* PC: Realtek RTL8029AS network card for the PCI bus by @Hexagon in https://github.com/Hexagon/hemulator/pull/1190
* Breakpoints: stop when the program reads or writes an address by @Hexagon in https://github.com/Hexagon/hemulator/pull/1191
* PC: save states by @Hexagon in https://github.com/Hexagon/hemulator/pull/1194
* Nintendo DS: breakpoints and Debug tab for both processors by @Hexagon in https://github.com/Hexagon/hemulator/pull/1195
* PC: start from CDs with a hard disk image by @Hexagon in https://github.com/Hexagon/hemulator/pull/1196
* Network: programs in the emulated PC can ping other computers on Windows too by @Oliodh in https://github.com/Hexagon/hemulator/pull/1198
* Keep more game saves: MSX save RAM and clock, SaveKey, High Score Cart by @Hexagon in https://github.com/Hexagon/hemulator/pull/1197
* PC docs: how to log on faster with Dial-Up Networking in Windows 98 by @Oliodh in https://github.com/Hexagon/hemulator/pull/1201
* N64: a little faster in games that flush the processor's cache or miss it often by @Oliodh in https://github.com/Hexagon/hemulator/pull/1202
* PC: a printer on LPT1, which saves what programs print as text or PostScript files by @Oliodh in https://github.com/Hexagon/hemulator/pull/1203
* NES: Bandai boards with EEPROM and Namco 163 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1205
* PC: loading a save state takes the hard disk back by @Hexagon in https://github.com/Hexagon/hemulator/pull/1207
* PC: monochrome video adapters, MDA and Hercules by @Hexagon in https://github.com/Hexagon/hemulator/pull/1209
* PC: text mode is drawn faster by @Hexagon in https://github.com/Hexagon/hemulator/pull/1208
#### Bug fixes
* PC: programs that sleep in the BIOS no longer slow the emulator down by @Hexagon in https://github.com/Hexagon/hemulator/pull/1175
* PC: copying files in a DOS window of Windows 95 no longer stops halfway by @Hexagon in https://github.com/Hexagon/hemulator/pull/1188
* x86: Windows 95 knows a 486, with the flags of a real 386 after DIV and IDIV by @Hexagon in https://github.com/Hexagon/hemulator/pull/1187
* Atari 7800: draw the last byte of overfull lines where the console's video chip does by @Oliodh in https://github.com/Hexagon/hemulator/pull/1204
* PC: floppy drives work in Windows 98 with its own driver by @Oliodh in https://github.com/Hexagon/hemulator/pull/1200
* PC: Windows 95 reads a floppy that is inserted after it started by @Hexagon in https://github.com/Hexagon/hemulator/pull/1206
#### Documentation
* PC docs: Windows 95 moved to Pentium with ACPI, and how to repair it by @Hexagon in https://github.com/Hexagon/hemulator/pull/1185
* PC docs: network cards tested in Windows 95, Windows 3.1 and DOS by @Hexagon in https://github.com/Hexagon/hemulator/pull/1192
#### Dependency updates
* chore(deps): update rust crate ureq to v3.6.1 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1148
* fix(deps): update rust crate windows-sys to 0.101 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/1199

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.46...v0.0.47

## [v0.0.46](https://github.com/Hexagon/hemulator/releases/tag/v0.0.46) - 2026-12-27

<!-- Release notes generated using configuration in .github/release.yml at v0.0.46 -->

### What's Changed
#### New features
* PC: start from a CD, and Windows 98 uses its hard disk driver by @Oliodh in https://github.com/Hexagon/hemulator/pull/1109
* Export and import projects as packages by @Hexagon in https://github.com/Hexagon/hemulator/pull/1147
* PC: machine types that decide the hardware and the BIOS by @Hexagon in https://github.com/Hexagon/hemulator/pull/1162
* PC: BIOS functions for systems up to Windows XP and Linux by @Hexagon in https://github.com/Hexagon/hemulator/pull/1166
* PC: faster disks and CDs with DMA, and a PS/2 mouse, on the machine types with PCI by @Hexagon in https://github.com/Hexagon/hemulator/pull/1171
* PC: machine type "Pentium with ACPI", for Windows 2000 and XP (untested) and Linux by @Hexagon in https://github.com/Hexagon/hemulator/pull/1172
#### Bug fixes
* hemu --version: list all systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1113
* Super Mario Kart shows its tracks, and each N64 controller has a Controller Pak by @Oliodh in https://github.com/Hexagon/hemulator/pull/1124
* PC: BIOS functions use the lower half of SI, DI and BX, so more CDs start by @Hexagon in https://github.com/Hexagon/hemulator/pull/1126
* NES homebrew can save on UNROM 512 cartridges, and PC programs get the right answers about the CD drive by @Oliodh in https://github.com/Hexagon/hemulator/pull/1141
* PC: Pentium models have the CR4 register by @Hexagon in https://github.com/Hexagon/hemulator/pull/1150
* PC: do not lose a disk interrupt when the CD-ROM drive also asks for one by @Hexagon in https://github.com/Hexagon/hemulator/pull/1151
* PC Engine: run homebrew cards with 2 MB by @Hexagon in https://github.com/Hexagon/hemulator/pull/1160
* Game Boy Advance games are as loud as other systems, and no longer clip by @Oliodh in https://github.com/Hexagon/hemulator/pull/1153
* Atari 2600: keep high scores that FA2 cartridges save by @Hexagon in https://github.com/Hexagon/hemulator/pull/1168
* PC Engine: raise the volume toward that of the other systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1170
#### Documentation
* Docs: when to change Start from during Windows 95 Setup by @Hexagon in https://github.com/Hexagon/hemulator/pull/1121
* Docs: Windows 95 can be installed with the 3D card in place by @Hexagon in https://github.com/Hexagon/hemulator/pull/1159
* Docs: tick the sound box in Windows 95 Setup by @Hexagon in https://github.com/Hexagon/hemulator/pull/1167

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.45...v0.0.46

## [v0.0.45](https://github.com/Hexagon/hemulator/releases/tag/v0.0.45) - 2026-12-26

<!-- Release notes generated using configuration in .github/release.yml at v0.0.45 -->

### What's Changed
#### New features
* Nintendo 64: draw detail textures eight pixels at a time by @Hexagon in https://github.com/Hexagon/hemulator/pull/1057
* Stop at breakpoints between instructions on all systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1061
* PC Engine / TurboGrafx-16 and SuperGrafx: new system by @Oliodh in https://github.com/Hexagon/hemulator/pull/1058
* PC: add the Eizo EXEGA-II, an EGA card with Chips and Technologies chips by @Oliodh in https://github.com/Hexagon/hemulator/pull/1083
* SNES: run SA-1 games, and fix HDMA with indirect addresses by @Hexagon in https://github.com/Hexagon/hemulator/pull/1104
#### Bug fixes
* PlayStation: show the whole picture in interlaced 480-line mode by @Hexagon in https://github.com/Hexagon/hemulator/pull/1071
* Game Boy: no blank flash after loading a save state by @Hexagon in https://github.com/Hexagon/hemulator/pull/1072
* C64: keep the automatic start in save states by @Hexagon in https://github.com/Hexagon/hemulator/pull/1073
* Atari 2600: keep the sound in time with the picture by @Hexagon in https://github.com/Hexagon/hemulator/pull/1075
* PC: games that wait for the screen run about twice as fast by @Hexagon in https://github.com/Hexagon/hemulator/pull/1076
* MSX, Atari 800: keep the automatic start in save states by @Hexagon in https://github.com/Hexagon/hemulator/pull/1078
* Even out the volume between systems by @Hexagon in https://github.com/Hexagon/hemulator/pull/1077
* Save states: no click in the sound after loading by @Hexagon in https://github.com/Hexagon/hemulator/pull/1079
* C64: save the disk also while the drive runs by @Hexagon in https://github.com/Hexagon/hemulator/pull/1081
* PC: DOS extender programs that call DOS often run a quarter faster by @Hexagon in https://github.com/Hexagon/hemulator/pull/1082
* Do not overwrite a memory card that can't be read by @Hexagon in https://github.com/Hexagon/hemulator/pull/1084
* C64: do not search a blank tape forever by @Hexagon in https://github.com/Hexagon/hemulator/pull/1085
* SNES: let SA-1 games write their battery save by @Hexagon in https://github.com/Hexagon/hemulator/pull/1099
* Game Boy: save the EEPROM of a loaded state by @Hexagon in https://github.com/Hexagon/hemulator/pull/1100
* Atari 7800: DMA timing, timer and interrupts match the MiSTer core by @Hexagon in https://github.com/Hexagon/hemulator/pull/1089
* SNES: fix the memory map of cartridges above 4 MB (ExHiROM) by @Hexagon in https://github.com/Hexagon/hemulator/pull/1106
#### Documentation
* Add the licenses of the FreeDOS boot disks by @Hexagon in https://github.com/Hexagon/hemulator/pull/1103
#### Dependency updates
* Update the symphonia audio library to 0.6 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1059

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.44...v0.0.45

## [v0.0.44](https://github.com/Hexagon/hemulator/releases/tag/v0.0.44) - 2026-12-26

<!-- Release notes generated using configuration in .github/release.yml at v0.0.44 -->

### What's Changed
#### New features
* PC: presets for complete machines and a New PC guide by @Hexagon in https://github.com/Hexagon/hemulator/pull/996
* Master System: add the FM sound unit by @Hexagon in https://github.com/Hexagon/hemulator/pull/1041
* Atari 7800: run Souper cartridges with ROM banks and RAM by @Hexagon in https://github.com/Hexagon/hemulator/pull/1042
* Nintendo DS: the touch screen, with the mouse as the pen by @Hexagon in https://github.com/Hexagon/hemulator/pull/1043
* Nintendo DS: sound by @Hexagon in https://github.com/Hexagon/hemulator/pull/1044
* Nintendo 64: up to three times as fast in 3D scenes, and European games at their own speed by @Oliodh in https://github.com/Hexagon/hemulator/pull/1050
* Open games in zip archives without unpacking them by @Hexagon in https://github.com/Hexagon/hemulator/pull/1054
#### Bug fixes
* Linux: packages for ordinary PCs start on Ubuntu 24.04 and Debian 13, and the .deb installs SDL2 by @Hexagon in https://github.com/Hexagon/hemulator/pull/998
* Game Boy Advance and Nintendo DS: fix games that stopped, crashed or were silent by @Hexagon in https://github.com/Hexagon/hemulator/pull/1040
* Nintendo 64: fix crashes and a black screen in libdragon games by @Hexagon in https://github.com/Hexagon/hemulator/pull/1052
* PC: the mouse works in Windows 95 Setup by @Hexagon in https://github.com/Hexagon/hemulator/pull/1055
#### Documentation
* Docs: link the screenshot credits in the dial-up guide by @Hexagon in https://github.com/Hexagon/hemulator/pull/994
* Docs: link the download page straight to the files of v0.0.43 by @Hexagon in https://github.com/Hexagon/hemulator/pull/997
* Docs: build the site with ombryt 0.7.0 by @Hexagon in https://github.com/Hexagon/hemulator/pull/1000

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.43...v0.0.44

## [v0.0.43](https://github.com/Hexagon/hemulator/releases/tag/v0.0.43) - 2026-12-26

<!-- Release notes generated using configuration in .github/release.yml at v0.0.43 -->

### What's Changed
#### New features
* Add the Atari 400/800, XL and XE: programs, disks, tapes and cartridges, no BIOS needed by @Oliodh in https://github.com/Hexagon/hemulator/pull/966
* Sega Saturn is functional: 3D graphics, effects, timing and disc fixes by @Hexagon in https://github.com/Hexagon/hemulator/pull/975
* --no-gui shows the picture like the GUI does, and --fullscreen by @Hexagon in https://github.com/Hexagon/hemulator/pull/982
* PC: General MIDI music and ADPCM on the Sound Blaster 16 by @Hexagon in https://github.com/Hexagon/hemulator/pull/983
* VGA monitor filter, and CRT filters that keep bright colors by @Hexagon in https://github.com/Hexagon/hemulator/pull/985
* PC: 3dfx Voodoo and Voodoo2 cards by @Hexagon in https://github.com/Hexagon/hemulator/pull/984
* PC: faster 3D in Windows 95 by @Hexagon in https://github.com/Hexagon/hemulator/pull/989
* Game reports: issue form and compatibility list by @Hexagon in https://github.com/Hexagon/hemulator/pull/991
* PC: use a folder on the computer as drive D: in DOS and Windows by @Hexagon in https://github.com/Hexagon/hemulator/pull/990
* PC: modem with dial-up internet for Windows 3.1 and 95 by @Hexagon in https://github.com/Hexagon/hemulator/pull/988
#### Bug fixes
* Include third-party licenses in every download, and fix accented letters on the PC by @Hexagon in https://github.com/Hexagon/hemulator/pull/970
* Fix cycle counts and rare results of the SNES CPU (65C816) by @Hexagon in https://github.com/Hexagon/hemulator/pull/973
* NES: Micro Machines no longer freezes in the first race by @Hexagon in https://github.com/Hexagon/hemulator/pull/978
* NES: MMC2 and MMC4 change pattern banks in the middle of a line by @Hexagon in https://github.com/Hexagon/hemulator/pull/979
* SNES open bus, INT 15h E820h, INT 2Fh and unused APU types by @Hexagon in https://github.com/Hexagon/hemulator/pull/980
#### Documentation
* Remove a commercial ROM and credit third-party material on the site by @Hexagon in https://github.com/Hexagon/hemulator/pull/969
#### Dependency updates
* fix(deps): update rust crate lz4_flex to v1 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/967
#### Other changes
* Smoke tests for picture, sound and controls of every system by @Hexagon in https://github.com/Hexagon/hemulator/pull/968
* Add the banner to the top of the README by @Hexagon in https://github.com/Hexagon/hemulator/pull/971
* Complete the 8080 and SPC700 cores, and add SingleStepTests runners by @Hexagon in https://github.com/Hexagon/hemulator/pull/974
* Documentation site: build with ombryt 0.5.0 by @Hexagon in https://github.com/Hexagon/hemulator/pull/977
* x86: segment limits, model differences and debug exceptions by @Hexagon in https://github.com/Hexagon/hemulator/pull/976
* Chips: fill the gaps in PC support chips, Z80, ARM7TDMI and sound by @Hexagon in https://github.com/Hexagon/hemulator/pull/981
* Link the Microsoft screenshot credit to Microsoft's terms by @Hexagon in https://github.com/Hexagon/hemulator/pull/992

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.42...v0.0.43

## [v0.0.42](https://github.com/Hexagon/hemulator/releases/tag/v0.0.42) - 2026-12-25

<!-- Release notes generated using configuration in .github/release.yml at v0.0.42 -->

### What's Changed
#### New features
* Add the Sega Saturn: both CPUs, video, sound, discs and saves, no BIOS needed by @Hexagon in https://github.com/Hexagon/hemulator/pull/964
#### Other changes
* PC: Super VGA adapter (Cirrus GD5446) and PCI bus by @Hexagon in https://github.com/Hexagon/hemulator/pull/963
* PC: Sound Blaster 16 with OPL3, and a game port for gamepads by @Hexagon in https://github.com/Hexagon/hemulator/pull/965

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.41...v0.0.42

## [v0.0.41](https://github.com/Hexagon/hemulator/releases/tag/v0.0.41) - 2026-12-25

<!-- Release notes generated using configuration in .github/release.yml at v0.0.41 -->

### What's Changed
#### New features
* MSX: disk drives and Disk BASIC by @Hexagon in https://github.com/Hexagon/hemulator/pull/955
* MSX: MSX-MUSIC (FM-PAC) and mouse by @Hexagon in https://github.com/Hexagon/hemulator/pull/958
#### Bug fixes
* NES: samples through the DMC and $4011 sound right, and notes have the right pitch by @Hexagon in https://github.com/Hexagon/hemulator/pull/960
#### Documentation
* Windows installer is the default download by @Hexagon in https://github.com/Hexagon/hemulator/pull/949
* Docs: reference pages in sync with the code, and pages for more chips by @Hexagon in https://github.com/Hexagon/hemulator/pull/947
* Docs: a page for the YM2413 sound chip by @Hexagon in https://github.com/Hexagon/hemulator/pull/961
#### Other changes
* C64: 24 more kinds of cartridges, and saves on the GMod2 by @Hexagon in https://github.com/Hexagon/hemulator/pull/956
* Docs: a page for each system, with a short overview by @Hexagon in https://github.com/Hexagon/hemulator/pull/951
* PC: let interrupts in after STI in the fast core by @Hexagon in https://github.com/Hexagon/hemulator/pull/957
* C64: breakpoints stop inside a frame, and the GUI pauses there by @Hexagon in https://github.com/Hexagon/hemulator/pull/959
* x86: undo far transfers that fault halfway by @Hexagon in https://github.com/Hexagon/hemulator/pull/962

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.40...v0.0.41

## [v0.0.40](https://github.com/Hexagon/hemulator/releases/tag/v0.0.40) - 2026-12-24

<!-- Release notes generated using configuration in .github/release.yml at v0.0.40 -->

### What's Changed
#### New features
* Atari 2600: complete, clock by clock emulation by @Hexagon in https://github.com/Hexagon/hemulator/pull/805
* Game & Watch: rewrite the emulator and make it playable by @Hexagon in https://github.com/Hexagon/hemulator/pull/806
* C64: cycle-accurate rewrite with 1541 drive, tapes, cartridges and memory expansions by @Hexagon in https://github.com/Hexagon/hemulator/pull/809
* Mega Drive: rewrite with all chips on one clock, Z80, save RAM and six-button pads by @Hexagon in https://github.com/Hexagon/hemulator/pull/811
* Game Boy and Game Boy Color: cycle-accurate rewrite with double speed, more cartridges and saves on disk by @Hexagon in https://github.com/Hexagon/hemulator/pull/812
* PS1: now functional, with correct frame rate, complete GTE, line-by-line picture and sound fixes by @Hexagon in https://github.com/Hexagon/hemulator/pull/813
* N64: working save states, and games keep their saves by @Hexagon in https://github.com/Hexagon/hemulator/pull/814
* N64: Donkey Kong 64 continues past its opening story by @Hexagon in https://github.com/Hexagon/hemulator/pull/816
* N64: faster in heavy 3D scenes by @Hexagon in https://github.com/Hexagon/hemulator/pull/820
* N64: now Functional; more ROM headers recognised by @Hexagon in https://github.com/Hexagon/hemulator/pull/822
* Atari 2600: DPC+ and CDF homebrew cartridges, light gun, trackball and mouse by @Hexagon in https://github.com/Hexagon/hemulator/pull/826
* Open .hemu projects for every system, with all of their settings by @Hexagon in https://github.com/Hexagon/hemulator/pull/827
* Connect the keyboard shortcuts, remember the window size, add a start page by @Hexagon in https://github.com/Hexagon/hemulator/pull/828
* Display filters on the GPU, at the resolution of the window by @Hexagon in https://github.com/Hexagon/hemulator/pull/832
* Show pictures with the proportions of the original screens by @Hexagon in https://github.com/Hexagon/hemulator/pull/833
* Atari 7800: new system, no BIOS needed by @Oliodh in https://github.com/Hexagon/hemulator/pull/834
* Atari 2600: ARM code in DPC+ and CDF cartridges takes time by @Hexagon in https://github.com/Hexagon/hemulator/pull/839
* Installed copies save games, settings and screenshots in the user's folder by @Hexagon in https://github.com/Hexagon/hemulator/pull/894
* PC: CGA and EGA adapters with their registers, memory and graphics modes by @Hexagon in https://github.com/Hexagon/hemulator/pull/897
* VGA: smooth scrolling, right split line and changes in the middle of the picture by @Hexagon in https://github.com/Hexagon/hemulator/pull/898
* CHIP-8: keys can be chosen, and gamepads work by @Hexagon in https://github.com/Hexagon/hemulator/pull/903
* NES: 38 more cartridge boards, and three that did not work by @Hexagon in https://github.com/Hexagon/hemulator/pull/904
* Add the Nintendo DS: both CPUs, 2D graphics, cartridge and saves by @Oliodh in https://github.com/Hexagon/hemulator/pull/906
* NES: MMC5 with interrupts, tile attributes, split screen and sound by @Hexagon in https://github.com/Hexagon/hemulator/pull/907
* Window: fullscreen without menus, rests when idle, files can be dropped by @Hexagon in https://github.com/Hexagon/hemulator/pull/908
* Volume, mute and fast forward by @Hexagon in https://github.com/Hexagon/hemulator/pull/910
* Machine settings: one list for all systems, with video adapter and boot order for the PC by @Hexagon in https://github.com/Hexagon/hemulator/pull/915
* Save states: the menu shows times and empty slots, and each slot has its own file by @Hexagon in https://github.com/Hexagon/hemulator/pull/917
* Add MSX and MSX2, with cartridges and a built-in BIOS by @Hexagon in https://github.com/Hexagon/hemulator/pull/936
* Windows installer (MSI) that upgrades the installed version by @Hexagon in https://github.com/Hexagon/hemulator/pull/934
* MSX: tapes and built-in BASIC by @Hexagon in https://github.com/Hexagon/hemulator/pull/948
#### Bug fixes
* Complete save states for NES, SNES, GBA, SMS, Game Gear and CHIP-8. Older save states for NES, SNES, CHIP-8 and Game Boy (Color) can no longer be loaded by @Hexagon in https://github.com/Hexagon/hemulator/pull/821
* Battery saves for NES, SNES, GBA and SMS/Game Gear, and no more lost save states or disk writes by @Hexagon in https://github.com/Hexagon/hemulator/pull/825
* Open games the same way from the command line, file dialog and recent files by @Hexagon in https://github.com/Hexagon/hemulator/pull/830
* NES: European games keep their save files and save states by @Hexagon in https://github.com/Hexagon/hemulator/pull/840
* CHIP-8: programs that run past the end of memory no longer stop the emulator by @Hexagon in https://github.com/Hexagon/hemulator/pull/841
* SMS and Game Gear: right background color, sprites cut off at the edges by @Hexagon in https://github.com/Hexagon/hemulator/pull/884
* Master System: American games run at the right speed by @Hexagon in https://github.com/Hexagon/hemulator/pull/885
* Master System: working second controller and PAUSE button by @Hexagon in https://github.com/Hexagon/hemulator/pull/886
* Master System: games find an export console by @Hexagon in https://github.com/Hexagon/hemulator/pull/887
* Master System: Codemasters cartridges are recognised by @Hexagon in https://github.com/Hexagon/hemulator/pull/888
* GBA: BIOS calls give the right results and cannot crash by @Hexagon in https://github.com/Hexagon/hemulator/pull/889
* ARM7 processor: all instructions behave as on the hardware by @Hexagon in https://github.com/Hexagon/hemulator/pull/890
* GBA: working Reset, and save memory for more cartridges by @Hexagon in https://github.com/Hexagon/hemulator/pull/892
* SNES, N64, Master System: Reset starts the machine again by @Hexagon in https://github.com/Hexagon/hemulator/pull/893
* Saving with --no-gui, and errors and crashes the user can see by @Hexagon in https://github.com/Hexagon/hemulator/pull/896
* PC speaker: steady tones, short sounds and digitized sound by @Hexagon in https://github.com/Hexagon/hemulator/pull/900
* PC: old floppy formats, boot disks without DOS, and nothing above the installed memory by @Hexagon in https://github.com/Hexagon/hemulator/pull/901
* CHIP-8: each program runs with the interpreter it was written for by @Hexagon in https://github.com/Hexagon/hemulator/pull/902
* NES: MMC1 with large programs and RAM, MMC2/MMC4 latches, MMC3 with pattern RAM by @Hexagon in https://github.com/Hexagon/hemulator/pull/905
* Every system runs at its own speed by @Hexagon in https://github.com/Hexagon/hemulator/pull/909
* Game Gear: stereo sound, link port registers and region by @Hexagon in https://github.com/Hexagon/hemulator/pull/911
* SNES: the picture is drawn line by line by @Hexagon in https://github.com/Hexagon/hemulator/pull/912
* SNES: PAL cartridges run at 50 Hz, and pictures of 239 lines by @Hexagon in https://github.com/Hexagon/hemulator/pull/913
* GBA: memory takes the time it takes on the hardware by @Hexagon in https://github.com/Hexagon/hemulator/pull/914
* PC: the start screen stays until there is a disk to start from by @Hexagon in https://github.com/Hexagon/hemulator/pull/916
* Scaling and open panels are remembered, and mistakes on the command line are reported by @Hexagon in https://github.com/Hexagon/hemulator/pull/918
#### Documentation
* docs: plan for reusable crates and rule to keep chips generic by @Hexagon in https://github.com/Hexagon/hemulator/pull/804
* Documentation site: build with ombryt 0.1.5 by @Hexagon in https://github.com/Hexagon/hemulator/pull/807
* Documentation site: fix the build and check it on pull requests by @Hexagon in https://github.com/Hexagon/hemulator/pull/810
* C64: more options in the development tool, and first commercial game tested by @Hexagon in https://github.com/Hexagon/hemulator/pull/815
* Documentation site: build with ombryt 0.2.2 by @Hexagon in https://github.com/Hexagon/hemulator/pull/817
* Documentation: correct N64, save state and file type information by @Hexagon in https://github.com/Hexagon/hemulator/pull/819
* Documentation: clearer status for each system, site built with ombryt 0.3.0 by @Hexagon in https://github.com/Hexagon/hemulator/pull/823
#### Dependency updates
* fix(deps): update cranelift crates to 0.139 together by @Hexagon in https://github.com/Hexagon/hemulator/pull/808
* Update Rust crate zune-jpeg to v0.5.19 by @renovate[bot] in https://github.com/Hexagon/hemulator/pull/829
#### Other changes
* Docs: Tomb Raider on Game Boy Color matches Gambatte by @Hexagon in https://github.com/Hexagon/hemulator/pull/818
* SNES: Doom runs (Super FX bus wait, SPC700 and PPU/DMA accuracy fixes) by @Hexagon in https://github.com/Hexagon/hemulator/pull/824
* docs(n64): test results after the memory and RDP timing change by @Hexagon in https://github.com/Hexagon/hemulator/pull/831
* fix(n64): show YUV video, pass nemu64-test, scan out line by line by @Hexagon in https://github.com/Hexagon/hemulator/pull/835
* N64: South Park at full speed, every frame shown when behind; NES: European games at PAL speed by @Oliodh in https://github.com/Hexagon/hemulator/pull/837
* Atari 7800: European games at PAL timing, RAM for Epyx games by @Oliodh in https://github.com/Hexagon/hemulator/pull/838
* N64: idle RDP workers poll briefly before sleeping (+12 % in DK64) by @Hexagon in https://github.com/Hexagon/hemulator/pull/920
* Fix clippy 1.101 lint that fails CI on main by @Hexagon in https://github.com/Hexagon/hemulator/pull/921
* N64: CPU recompiler handles FPU loads, stores and moves, and compiles less by @Hexagon in https://github.com/Hexagon/hemulator/pull/922
* Fix overflow in the VR4300 FPU move test in debug builds by @Hexagon in https://github.com/Hexagon/hemulator/pull/923
* Documentation site: build with ombryt 0.4.1 by @Hexagon in https://github.com/Hexagon/hemulator/pull/931
* PC: x87 floating point unit and MMX by @Hexagon in https://github.com/Hexagon/hemulator/pull/933
* C64: fast loaders that decode while reading no longer hang by @Hexagon in https://github.com/Hexagon/hemulator/pull/935
* Site: complete the PC interrupt page, and footer links by @Hexagon in https://github.com/Hexagon/hemulator/pull/937
* PC: run decoded blocks of instructions on the 386 and later by @Hexagon in https://github.com/Hexagon/hemulator/pull/940
* C64: paddles and the 1351 mouse by @Hexagon in https://github.com/Hexagon/hemulator/pull/939
* PC: IDE hard disk and ATAPI CD-ROM drive by @Hexagon in https://github.com/Hexagon/hemulator/pull/950
* C64: P00 files load again by @Hexagon in https://github.com/Hexagon/hemulator/pull/954

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39...v0.0.40

## [v0.0.39](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39) - 2026-12-23

### What's Changed
#### New features
* New systems: Mega Drive, PlayStation, Game Boy Advance and Game & Watch by @Oliodh in [36bd37bb](https://github.com/Hexagon/hemulator/commit/36bd37bbe4b71291b767a5d1167e09f9e8d2b4a4), [1732258b](https://github.com/Hexagon/hemulator/commit/1732258b318bd8ee0208737dc6b30ca061e9e813), [f6be0595](https://github.com/Hexagon/hemulator/commit/f6be059549a9bf30cdc193b3c907b3741b144c69), [830e960c](https://github.com/Hexagon/hemulator/commit/830e960c796ae901e329df47c00e8c08d2ecd9f7)
* Commodore 64: new system, with an inspector and a debugger by @Hexagon and @Copilot in [#682](https://github.com/Hexagon/hemulator/pull/682), [#686](https://github.com/Hexagon/hemulator/pull/686), [#690](https://github.com/Hexagon/hemulator/pull/690)
* PlayStation: discs in CUE, BIN and ISO files, controllers and memory cards by @Hexagon in [#771](https://github.com/Hexagon/hemulator/pull/771), [#772](https://github.com/Hexagon/hemulator/pull/772)
* PlayStation: 3D calculations (GTE), sound, CD audio and video sequences by @Hexagon and @Copilot in [#601](https://github.com/Hexagon/hemulator/pull/601), [#640](https://github.com/Hexagon/hemulator/pull/640), [#646](https://github.com/Hexagon/hemulator/pull/646), [#773](https://github.com/Hexagon/hemulator/pull/773), [#774](https://github.com/Hexagon/hemulator/pull/774)
* PlayStation: the graphics chip draws exactly, and the processor, graphics, memory transfers and video take the time they take on the hardware by @Hexagon and @Copilot in [#649](https://github.com/Hexagon/hemulator/pull/649), [#770](https://github.com/Hexagon/hemulator/pull/770), [#775](https://github.com/Hexagon/hemulator/pull/775), [#777](https://github.com/Hexagon/hemulator/pull/777), [#778](https://github.com/Hexagon/hemulator/pull/778), [#783](https://github.com/Hexagon/hemulator/pull/783), [#784](https://github.com/Hexagon/hemulator/pull/784)
* PlayStation: save states by @Hexagon in [#776](https://github.com/Hexagon/hemulator/pull/776)
* PlayStation: PS-X EXE programs can be started without a disc by @Hexagon in [#769](https://github.com/Hexagon/hemulator/pull/769)
* N64: low-level emulation of the processors, graphics, video and sound by @Hexagon in [#741](https://github.com/Hexagon/hemulator/pull/741), [#743](https://github.com/Hexagon/hemulator/pull/743), [#746](https://github.com/Hexagon/hemulator/pull/746), [#747](https://github.com/Hexagon/hemulator/pull/747)
* N64: recompilers for the CPU and the RSP, graphics on several threads, and idle loops are skipped by @Hexagon in [#748](https://github.com/Hexagon/hemulator/pull/748), [#759](https://github.com/Hexagon/hemulator/pull/759), [#779](https://github.com/Hexagon/hemulator/pull/779), [#780](https://github.com/Hexagon/hemulator/pull/780), [#781](https://github.com/Hexagon/hemulator/pull/781), [#785](https://github.com/Hexagon/hemulator/pull/785)
* N64: lighting, textures, depth, blending and sound for commercial games by @Hexagon and @Copilot in [#549](https://github.com/Hexagon/hemulator/pull/549), [#552](https://github.com/Hexagon/hemulator/pull/552), [#679](https://github.com/Hexagon/hemulator/pull/679), [#681](https://github.com/Hexagon/hemulator/pull/681), [#683](https://github.com/Hexagon/hemulator/pull/683), [#694](https://github.com/Hexagon/hemulator/pull/694), [#695](https://github.com/Hexagon/hemulator/pull/695), [#697](https://github.com/Hexagon/hemulator/pull/697)
* N64: games keep their saves in the cartridge (EEPROM, SRAM, FlashRAM) and on the Controller Pak by @Hexagon and @Copilot in [#556](https://github.com/Hexagon/hemulator/pull/556), [#602](https://github.com/Hexagon/hemulator/pull/602), [#641](https://github.com/Hexagon/hemulator/pull/641), [#768](https://github.com/Hexagon/hemulator/pull/768)
* Atari 5200: cycle-accurate emulation, no BIOS needed, and .bin files are recognized by @Hexagon in [#796](https://github.com/Hexagon/hemulator/pull/796), [#797](https://github.com/Hexagon/hemulator/pull/797)
* SG-1000: complete emulation, and the SC-3000 with keyboard and tape by @Hexagon in [#800](https://github.com/Hexagon/hemulator/pull/800)
* PC: MS-DOS 6.22, Windows 3.1, Windows 95 and Small Linux start by @Hexagon in [#739](https://github.com/Hexagon/hemulator/pull/739), [#742](https://github.com/Hexagon/hemulator/pull/742), [#745](https://github.com/Hexagon/hemulator/pull/745), [#756](https://github.com/Hexagon/hemulator/pull/756), [#761](https://github.com/Hexagon/hemulator/pull/761)
* PC: 286 and 386 processors with protected mode, paging and virtual-8086 mode by @Hexagon in [#729](https://github.com/Hexagon/hemulator/pull/729), [#740](https://github.com/Hexagon/hemulator/pull/740), [#744](https://github.com/Hexagon/hemulator/pull/744), [#755](https://github.com/Hexagon/hemulator/pull/755)
* PC: VGA with its 16-color and 256-color modes by @Hexagon in [#733](https://github.com/Hexagon/hemulator/pull/733)
* PC: serial ports with a mouse, and the window captures the mouse by @Hexagon in [#734](https://github.com/Hexagon/hemulator/pull/734), [#735](https://github.com/Hexagon/hemulator/pull/735)
* PC: all keys, and keyboard layouts with KEYB by @Hexagon in [#758](https://github.com/Hexagon/hemulator/pull/758)
* PC: ready-to-use disk images, changes are saved in the image files, and processor and memory can be chosen in the window by @Hexagon in [#753](https://github.com/Hexagon/hemulator/pull/753), [#757](https://github.com/Hexagon/hemulator/pull/757)
* PC: sound from the PC speaker by @Hexagon and @Copilot in [#538](https://github.com/Hexagon/hemulator/pull/538)
* SNES: complete Super FX chip by @Hexagon in [#764](https://github.com/Hexagon/hemulator/pull/764)
* SNES: more commands of the DSP-1 chip by @Hexagon and @Copilot in [#542](https://github.com/Hexagon/hemulator/pull/542)
* SNES: mosaic, timer interrupts, and counters for the position in the picture by @Copilot and @Hexagon in [#523](https://github.com/Hexagon/hemulator/pull/523), [#535](https://github.com/Hexagon/hemulator/pull/535), [#538](https://github.com/Hexagon/hemulator/pull/538)
* SNES: faster emulation by @Hexagon and @Copilot in [#505](https://github.com/Hexagon/hemulator/pull/505)
* Master System: pictures with 224 and 240 lines, sprite priority, and the older TMS9918A modes by @Hexagon and @Copilot in [#530](https://github.com/Hexagon/hemulator/pull/530), [#531](https://github.com/Hexagon/hemulator/pull/531)
* Master System: use your own BIOS by @Copilot in [#515](https://github.com/Hexagon/hemulator/pull/515)
* ColecoVision: controls for two players by @Copilot in [#513](https://github.com/Hexagon/hemulator/pull/513), [#514](https://github.com/Hexagon/hemulator/pull/514)
* SG-1000 and ColecoVision: sound by @Hexagon and @Copilot in [#537](https://github.com/Hexagon/hemulator/pull/537)
* GBA: save states, processor exceptions and Huffman decompression by @Hexagon and @Copilot in [#573](https://github.com/Hexagon/hemulator/pull/573)
* CHIP-8: sound by @Hexagon and @Copilot in [#572](https://github.com/Hexagon/hemulator/pull/572)
* NES: MMC3A cartridges by @Hexagon and @Copilot in [#564](https://github.com/Hexagon/hemulator/pull/564)
* Gamepads (Xbox, PlayStation, Switch), with buttons you choose for each system by @Hexagon in [#765](https://github.com/Hexagon/hemulator/pull/765)
* Show how each system is emulated (low or high level, interpreter or recompiler) by @Hexagon in [#786](https://github.com/Hexagon/hemulator/pull/786)
* `--no-gui` runs a game in a simple window by @Hexagon and @Copilot in [#597](https://github.com/Hexagon/hemulator/pull/597)
* `--bios` chooses the BIOS for every system that has one by @Hexagon and @Copilot in [#529](https://github.com/Hexagon/hemulator/pull/529)
* Inspector and debugger for more systems, with faster viewers, and breakpoints in the window and on the command line by @Hexagon and @Copilot in [#540](https://github.com/Hexagon/hemulator/pull/540), [#566](https://github.com/Hexagon/hemulator/pull/566), [#574](https://github.com/Hexagon/hemulator/pull/574), [#644](https://github.com/Hexagon/hemulator/pull/644), [#685](https://github.com/Hexagon/hemulator/pull/685), [#689](https://github.com/Hexagon/hemulator/pull/689), [#691](https://github.com/Hexagon/hemulator/pull/691), [#692](https://github.com/Hexagon/hemulator/pull/692), [#728](https://github.com/Hexagon/hemulator/pull/728)
#### Bug fixes
* NES: cycle-accurate timing of processor, picture and sound, which fixes Bee 52 and Battletoads by @Hexagon and @Copilot in [#675](https://github.com/Hexagon/hemulator/pull/675), [#723](https://github.com/Hexagon/hemulator/pull/723), [#726](https://github.com/Hexagon/hemulator/pull/726)
* NES: MMC2 and MMC4 switch graphics on the right line by @Hexagon and @Copilot in [#583](https://github.com/Hexagon/hemulator/pull/583)
* NES: cartridges are recognized without the iNES header, and Bee 52 gets the right mirroring by @Hexagon in [#766](https://github.com/Hexagon/hemulator/pull/766)
* NES: sound channels are mixed as on the hardware by @Hexagon and @Copilot in [#560](https://github.com/Hexagon/hemulator/pull/560)
* SNES: clock-accurate sound in stereo, at the right speed by @Hexagon and @Copilot in [#546](https://github.com/Hexagon/hemulator/pull/546), [#548](https://github.com/Hexagon/hemulator/pull/548), [#553](https://github.com/Hexagon/hemulator/pull/553), [#567](https://github.com/Hexagon/hemulator/pull/567), [#569](https://github.com/Hexagon/hemulator/pull/569), [#630](https://github.com/Hexagon/hemulator/pull/630), [#730](https://github.com/Hexagon/hemulator/pull/730)
* SNES: 16x16 tiles and Mode 7 outside the map by @Copilot and @Hexagon in [#520](https://github.com/Hexagon/hemulator/pull/520), [#694](https://github.com/Hexagon/hemulator/pull/694)
* SNES: instructions of the 65C816 processor, and memory transfers that stop it by @Copilot and @Hexagon in [#520](https://github.com/Hexagon/hemulator/pull/520), [#546](https://github.com/Hexagon/hemulator/pull/546), [#598](https://github.com/Hexagon/hemulator/pull/598), [#631](https://github.com/Hexagon/hemulator/pull/631)
* N64: jumps of the processor, and the mixing of colors by @Hexagon and @Copilot in [#550](https://github.com/Hexagon/hemulator/pull/550), [#698](https://github.com/Hexagon/hemulator/pull/698)
* N64: controller input works by @Hexagon in [#746](https://github.com/Hexagon/hemulator/pull/746), [#765](https://github.com/Hexagon/hemulator/pull/765)
* GBA: sprites, mosaic, affine backgrounds, keypad interrupt and sound by @Hexagon, @Copilot and @Oliodh in [#571](https://github.com/Hexagon/hemulator/pull/571), [#592](https://github.com/Hexagon/hemulator/pull/592), [#782](https://github.com/Hexagon/hemulator/pull/782)
* GBA and Master System: sound with all its low tones by @Hexagon and @Copilot in [#627](https://github.com/Hexagon/hemulator/pull/627)
* Game Boy: picture interrupts and boot ROM by @Copilot in [#525](https://github.com/Hexagon/hemulator/pull/525)
* Master System: picture, interrupts, memory banks and processor by @Hexagon and @Copilot in [#554](https://github.com/Hexagon/hemulator/pull/554), [#593](https://github.com/Hexagon/hemulator/pull/593), [#600](https://github.com/Hexagon/hemulator/pull/600), [#648](https://github.com/Hexagon/hemulator/pull/648)
* Master System: games start with the real Sega BIOS by @Hexagon and @Copilot in [#650](https://github.com/Hexagon/hemulator/pull/650), [#653](https://github.com/Hexagon/hemulator/pull/653)
* ColecoVision: games start through the BIOS, with the right input, interrupts and MegaCart by @Hexagon and @Copilot in [#543](https://github.com/Hexagon/hemulator/pull/543), [#736](https://github.com/Hexagon/hemulator/pull/736)
* SG-1000, ColecoVision and Master System: sprites, and blanking of the picture by @Copilot in [#512](https://github.com/Hexagon/hemulator/pull/512), [#514](https://github.com/Hexagon/hemulator/pull/514), [#516](https://github.com/Hexagon/hemulator/pull/516), [#518](https://github.com/Hexagon/hemulator/pull/518)
* Atari 2600: joystick directions, and sprites that wrap around the edge by @Hexagon and @Copilot in [#587](https://github.com/Hexagon/hemulator/pull/587)
* PC: your own BIOS and more kinds of disk images can be opened by @Hexagon and @Copilot in [#637](https://github.com/Hexagon/hemulator/pull/637)
* PC: segment overrides no longer affect later instructions, which made TYPE in FreeDOS repeat itself by @Hexagon in [#722](https://github.com/Hexagon/hemulator/pull/722)
* PlayStation: Symphony of the Night and Tetris Plus no longer hang, and PAL pictures show all lines by @Oliodh in [#801](https://github.com/Hexagon/hemulator/pull/801)
* Every picture is shown, and the sound is smooth, when a system runs slower than real time by @Hexagon in [#763](https://github.com/Hexagon/hemulator/pull/763), [#787](https://github.com/Hexagon/hemulator/pull/787)
* Breakpoints and the instruction log work in all systems, and use much less memory by @Hexagon and @Copilot in [#565](https://github.com/Hexagon/hemulator/pull/565), [#590](https://github.com/Hexagon/hemulator/pull/590)
#### Documentation
* Documentation site: new guides, corrected references and better search results by @Hexagon in [#802](https://github.com/Hexagon/hemulator/pull/802)

### New Contributors
* @Oliodh made their first contribution in https://github.com/Hexagon/hemulator/pull/592

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.38...v0.0.39

## [v0.0.38](https://github.com/Hexagon/hemulator/releases/tag/v0.0.38) - 2026-01-18

### What's Changed

* Fix SNES window masking and implement color clipping by @Copilot in https://github.com/Hexagon/hemulator/pull/496
* Add sprite priority rotation and direct color mode to SNES PPU by @Copilot in https://github.com/Hexagon/hemulator/pull/495
* Add transparency documentation reference to SNES implementation by @Copilot in https://github.com/Hexagon/hemulator/pull/497
* [WIP] Review SNES SA1 register documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/499
* Document and fix SNES hardware timing to match superfamicom.org/timing specification by @Copilot in https://github.com/Hexagon/hemulator/pull/498
* Fix DMA/HDMA transfer modes 2 and 4, add wiki.superfamicom.org reference by @Copilot in https://github.com/Hexagon/hemulator/pull/500
* Fix SPC700 control register port clearing and document implementation status by @Copilot in https://github.com/Hexagon/hemulator/pull/501
* Add SNES tilemap viewer with visible window highlighting to inspector by @Copilot in https://github.com/Hexagon/hemulator/pull/502
* Add comprehensive SNES hardware edge case documentation and test coverage by @Copilot in https://github.com/Hexagon/hemulator/pull/504
* Implement complete S-DSP audio synthesis with BRR sample playback for SNES by @Copilot in https://github.com/Hexagon/hemulator/pull/503
* UI cleanup + add todo by @Hexagon in https://github.com/Hexagon/hemulator/pull/506

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.37...v0.0.38

## [v0.0.37](https://github.com/Hexagon/hemulator/releases/tag/v0.0.37) - 2026-01-17

### What's Changed

* SNES Color math fixes
* Implement hardware-accurate OAM/VRAM access restrictions for GBC by @Copilot in https://github.com/Hexagon/hemulator/pull/479
* Add missing file extensions to Getting Started documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/494

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.36...v0.0.37

## [v0.0.36](https://github.com/Hexagon/hemulator/releases/tag/v0.0.36) - 2026-01-17

### What's Changed
* Fix SNES BG layer character size handling for 16x16 tiles by @Copilot in https://github.com/Hexagon/hemulator/pull/490
* Fix Bad Dudes gray screen from corrupted iNES headers by @Copilot in https://github.com/Hexagon/hemulator/pull/491
* Fix NES PPU sprite overflow hardware bug implementation by @Copilot in https://github.com/Hexagon/hemulator/pull/492

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.35...v0.0.36

## [v0.0.35](https://github.com/Hexagon/hemulator/releases/tag/v0.0.35) - 2026-01-17

### What's Changed
* Add XYLR button mappings to controls documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/481
* Add SNES cartridge inspector support by @Copilot in https://github.com/Hexagon/hemulator/pull/480
* Update documentation: reorder navigation, replace deprecated F-keys with menu options, remove duplicate docs, streamline README by @Copilot in https://github.com/Hexagon/hemulator/pull/482
* Remove System-Specific Documentation section with broken links by @Copilot in https://github.com/Hexagon/hemulator/pull/483
* Fix SNES color conversion and sprite tile ordering by @Copilot in https://github.com/Hexagon/hemulator/pull/488

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.34...v0.0.35

## [v0.0.34](https://github.com/Hexagon/hemulator/releases/tag/v0.0.34) - 2026-01-16

### What's Changed

* Fix unimplemented tile decoders and improve TODO documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/470
* Review PR #467: Add save state support and document DSP-1 limitations by @Copilot in https://github.com/Hexagon/hemulator/pull/469
* Fix N64 viewport Y-axis transformation in RSP HLE by @Copilot in https://github.com/Hexagon/hemulator/pull/473
* Complete SNES color math implementation with sub-screen blending and window clipping by @Copilot in https://github.com/Hexagon/hemulator/pull/472
* Implement SuperFX graphics coprocessor by @Copilot in https://github.com/Hexagon/hemulator/pull/471
* Add default key mappings for X, Y, L, R buttons by @Copilot in https://github.com/Hexagon/hemulator/pull/474
* Restructure system selection workflow and menu organization by @Copilot in https://github.com/Hexagon/hemulator/pull/475
* Fix critical SNES VRAM and sprite rendering hardware bugs by @Copilot in https://github.com/Hexagon/hemulator/pull/478
* Fix NES PPU VBlank and sprite 0 hit timing for hardware accuracy (NTSC/PAL) by @Copilot in https://github.com/Hexagon/hemulator/pull/477

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.33...v0.0.34

## [v0.0.33](https://github.com/Hexagon/hemulator/releases/tag/v0.0.33) - 2026-01-15

### What's Changed
* Fix: Allow saving projects after system creation without ROM by @Copilot in https://github.com/Hexagon/hemulator/pull/466
* Add page crossing cycle penalties to 6502 CPU by @Copilot in https://github.com/Hexagon/hemulator/pull/458
* Add DSP-1 coprocessor support and enhancement chip framework for SNES by @Copilot in https://github.com/Hexagon/hemulator/pull/467

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.32...v0.0.33

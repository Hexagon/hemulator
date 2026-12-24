# Built-in BIOS

Two free implementations of the BIOS of the MSX and MSX2, written from scratch.
They are used when no other BIOS is mounted. The files are unchanged.

## C-BIOS 0.36

<https://cbios.github.io/>, as it comes with openMSX. It runs cartridges and
disks, and has no BASIC.

| File | Contents |
|------|----------|
| `cbios_main_msx1.rom`, `_eu`, `_jp` | BIOS of the MSX: international, European and Japanese |
| `cbios_main_msx2.rom`, `_eu`, `_jp` | BIOS of the MSX2 |
| `cbios_sub_msx2.rom` | Second part of the BIOS of the MSX2 |
| `cbios_music_cart.rom` | ROM of the FM-PAC (`cbios_music_cart_64k.rom` of openMSX) |
| `cbios_disk.rom` | Disk routines, made by zerobas |
| `cbios_logo_msx1.rom`, `cbios_logo_msx2.rom` | Start screen |

> Copyright (c) 2002-2005 BouKiCHi.  All rights reserved.  
> Copyright (c) 2003 Reikan.  All rights reserved.  
> Copyright (c) 2004-2006,2008-2010 Maarten ter Huurne.  All rights reserved.  
> Copyright (c) 2004-2006,2008-2011 Albert Beevendorp.  All rights reserved.  
> Copyright (c) 2004-2005 Patrick van Arkel.  All rights reserved.  
> Copyright (c) 2004,2010-2011 Manuel Bilderbeek.  All rights reserved.  
> Copyright (c) 2004-2006,2026 Joost Yervante Damad.  All rights reserved.  
> Copyright (c) 2004-2006 Jussi Pitkänen.  All rights reserved.  
> Copyright (c) 2004-2007 Eric Boon.  All rights reserved.  
>
> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions
> are met:
> 1. Redistributions of source code must retain the above copyright
>    notice, this list of conditions and the following disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright
>    notice, this list of conditions and the following disclaimer in the
>    documentation and/or other materials provided with the distribution.
>
> THIS SOFTWARE IS PROVIDED BY THE AUTHOR ``AS IS'' AND ANY EXPRESS OR
> IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
> OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED.
> IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY DIRECT, INDIRECT,
> INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT
> NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
> DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
> THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
> (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
> THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

## zerobas

<https://github.com/andete/zerobas>, nightly build from commit b7379d3 (December 2026):
BASIC for the MSX, on top of C-BIOS. Its prompt is `ZB` where a real MSX says `Ok`.

| File | Contents |
|------|----------|
| `zerobas_main.rom` | `zerobas-main-eu.rom`: C-BIOS and BASIC. `src/bios.rs` changes the byte with the region |
| `zerobas_sub.rom` | `sub.rom`: more of BASIC |
| `zerobas_disk.rom` | `disk.rom`: Disk BASIC |

The main ROM contains C-BIOS, under the license above. For the rest:

> BSD 2-Clause License
>
> Copyright (c) 2026 Joost Yervante Damad <joost@damad.be>
>
> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions are met:
>
> 1. Redistributions of source code must retain the above copyright notice, this
>    list of conditions and the following disclaimer.
>
> 2. Redistributions in binary form must reproduce the above copyright notice,
>    this list of conditions and the following disclaimer in the documentation
>    and/or other materials provided with the distribution.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
> AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
> IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
> DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
> FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
> DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
> SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
> CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
> OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
> OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

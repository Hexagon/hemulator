# Built-in BIOS

These files are C-BIOS 0.29a (<https://cbios.sourceforge.net/>), a free
implementation of the BIOS of the MSX and MSX2 that was written from scratch.
They are used when no other BIOS is mounted, and are the unchanged files of the
release:

| File | Contents |
|------|----------|
| `cbios_main_msx1.rom`, `cbios_main_msx1_jp.rom` | BIOS of the MSX, international and Japanese |
| `cbios_main_msx2.rom`, `cbios_main_msx2_jp.rom` | BIOS of the MSX2 |
| `cbios_sub.rom` | Second part of the BIOS of the MSX2 |
| `cbios_logo_msx1.rom`, `cbios_logo_msx2.rom` | Start screen |

The European versions differ in three bytes only, which `src/bios.rs` changes.

C-BIOS runs cartridges. It has no BASIC, and does not read tapes or disks.

> Copyright: 2002-2005 BouKiCHi  
>            2003      Reikan  
>            2004-2005 Patrick van Arkel  
>            2004-2006 Joost Yervante Damad  
>            2004-2006 Jussi Pitkänen  
>            2004-2008 Eric Boon  
>            2004-2011 Albert Beevendorp  
>            2004-2011 Manuel Bilderbeek  
>            2004-2014 Maarten ter Huurne  
>            2010      FRS  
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

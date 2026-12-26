# FreeDOS boot disks

Two floppy images in this repository contain FreeDOS, for tests of the PC emulator:

- `test_roms/pc/x86BOOT.img`: an unmodified copy of `144m/x86BOOT.img` from the Floppy Edition of FreeDOS 1.4 (2 April 2025)
- `workbench/images/x86boot.img`: the same disk with small test programs of this project (`TYPEEXAC.COM`, `TYPE21.COM`) added

FreeDOS is not part of Hemulator, and Hemulator's MIT license does not cover it. The programs are separate works by their own authors, mostly under the GNU General Public License. The emulator only runs them, as it runs any other disk. The images are not in Hemulator's release packages.

## Licenses

| Program | Files | License |
|---------|-------|---------|
| FreeDOS kernel | `KERNEL.SYS`, `KERNL386.SYS`, `COUNTRY.SYS`, `SETVER.SYS`, `SYS.COM` | GPL 2 |
| FreeCOM | `COMMAND.COM` | GPL 2 |
| Attrib, Deltree, FC, FDAPM, Free FDISK, Mem, More, XCopy | `ATTRIB.COM`, `DELTREE.COM`, `FC.EXE`, `FDAPM.COM`, `FDISK.EXE`, `FDISK.INI`, `MEM.EXE`, `MORE.EXE`, `XCOPY.EXE` | GPL 2 |
| Format | `FORMAT.EXE` | GPL |
| FreeDOS installer and helpers | `SETUP.BAT`, the other batch files, `CONFIGS`, `NLS` | GPL, any version (`SETLANG.BAT`: 2 or later) |
| V8Power Tools | `V*.COM`, `*.V8F` | GPL (any version), BSD 2-Clause or MIT |
| File Slicer | `SLICEREX.EXE`, `NLS/SLICER.*` | BSD 2-Clause |
| FDBanner | `FDBANNER.COM` | MIT |

The text of the GPL, version 2, is in [COPYING.FreeDOS](COPYING.FreeDOS). The licenses are those that the FreeDOS packages state.

## Source code

The FreeDOS project publishes the source code with the binaries:

- Release 1.4, with the sources on its CD and USB images: <https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/distributions/1.4/>
- Each package, with a `SOURCE` directory: <https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/repositories/1.4/>
- <https://www.freedos.org/download/>

If you replace an image, update this file, and link to the source code of the new version.

## File Slicer

> BSD 2-Clause License
>
> Copyright (c) 2019-2020, Jerome Shidel
> All rights reserved.
>
> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions are met:
>
> * Redistributions of source code must retain the above copyright notice, this
>   list of conditions and the following disclaimer.
>
> * Redistributions in binary form must reproduce the above copyright notice,
>   this list of conditions and the following disclaimer in the documentation
>   and/or other materials provided with the distribution.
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

## FDBanner

> MIT License
>
> Copyright (c) 2021 Jerome Shidel
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

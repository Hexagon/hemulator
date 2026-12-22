# Atari 5200 test ROMs

## test.a52: smoke test

8 KB cartridge written from scratch (`test.s`, build with `./build.sh`, needs
cc65). It shows a line of white text on blue, 16 color bars drawn by a display
list interrupt, and a gold bar (player 0) that the stick of controller 1
moves sideways, and plays a tone. Address `$3FFF` becomes `$A5` when the
collision between the bar and the text was registered correctly.

## acid5200.rom: Acid5200 1.2

Avery Lee's hardware accuracy test suite for the 5200: 47 tests of the 6502
(including undocumented instructions), ANTIC, GTIA and POKEY, most of them exact
to the cycle. All 47 pass. The ROM is the unmodified binary from
<https://www.virtualdub.org/altirra.html>, distributed under this license:

> Altirra Acid800 test suite
> Copyright (C) 2010-2022 Avery Lee, All Rights Reserved.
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

Both ROMs run as part of `cargo test -p emu_atari5200`.

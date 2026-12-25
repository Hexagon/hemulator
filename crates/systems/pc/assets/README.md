# Sound bank

`gm.bank` has the instruments for General MIDI: 128 programs and eight drum kits.
It is made from FluidR3 GM by Frank Wen (MIT License, in
[third-party.txt](../../../../packaging/licenses/third-party.txt)), which takes
148 MB:

```bash
apt-get download fluid-soundfont-gm && dpkg-deb -x fluid-soundfont-gm_*.deb fluid
python3 packaging/soundfont/make.py fluid/usr/share/sounds/sf2/FluidR3_GM.sf2 crates/systems/pc/assets/gm.bank
```

The script keeps one side of stereo samples and fewer samples over the keyboard,
and compresses them with Vorbis. The format is a SoundFont 2 with a few changes,
see `crates/core/src/midi/soundfont.rs`.

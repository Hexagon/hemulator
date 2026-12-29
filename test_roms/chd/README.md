# Discs in CHD files

CHD files made with `chdman` of MAME 0.264 from generated data, to test the reader in
`crates/core/src/optical/chd.rs` with files that it did not make itself.

| File | What is in it |
| --- | --- |
| `lzma.chd`, `deflate.chd`, `flac.chd`, `zstd.chd`, `none.chd` | The same disc with each way to compress it. Six tracks, of all types and with both kinds of pregap |
| `saturn.chd` | `test_roms/saturn/test.iso` |
| `ps1.chd`, `pcengine.chd`, `pc.chd` | Nothing but what shows which system the disc is for |
| `hard_disk.chd` | An empty hard disk, which is not a disc |

The test that makes them, and the data in them, is in `chd.rs`. `chdman` is in the package
`mame-tools` of Debian and Ubuntu:

```bash
cargo test -p emu_core --lib make_files -- --ignored
```

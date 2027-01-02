# UEFI firmware

OVMF, the UEFI firmware of EDK2 for virtual machines, as Debian has built it:

- `OVMF_CODE_4M.fd.gz`: the firmware
- `OVMF_VARS_4M.fd.gz`: its settings in a new machine. They are stored with each machine,
  so the layout of the flash (4 MB, blocks of 4 KB) must stay the same.

| | |
|-|-|
| Package | `ovmf-generic` 2026.11+ds-1 (edk2-stable202611), <https://packages.debian.org/source/sid/edk2> |
| Files | `/usr/share/OVMF/OVMF_CODE_4M.fd`, SHA-256 `fc61ed529356a0e234f08949b0e88794eac0b4406f7d0e296ade3a3c5952279e` |
| | `/usr/share/OVMF/OVMF_VARS_4M.fd`, SHA-256 `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e` |
| Changes by us | none, only packed with `gzip -9n` |
| Source | <https://github.com/tianocore/edk2> and the two patches in Debian's package |

The licenses (BSD-2-Clause-Patent, and for OpenSSL Apache-2.0) are in
`packaging/licenses/third-party.txt`. It has no Secure Boot: that is #1279.

To update it, take the two files from a newer package, pack them the same way, change this
page, and look in the package's `copyright` file for new licenses. The test
`tests/uefi.rs` starts it.

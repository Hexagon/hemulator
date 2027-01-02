# PC (64-bit)

A PC of today, for 64-bit systems that start with UEFI (#1280), and one of Hemulator's systems
(`src/system.rs`). How to use it is on its
[page](../../../docs/src/user/systems/pc-64-bit.md).

The processors are those of the host, through `crates/hypervisor`, so it runs only on
x86-64 with Linux (KVM) or Windows (Windows Hypervisor Platform). All else is emulated:

| Part | Emulated by |
|------|-------------|
| Disk | `emu_core::nvme` |
| CD and DVD drive, keyboard, pointer | `emu_core::usb`, on the controller `usb::xhci` |
| Interrupts, timer, clock, power | `io_apic`, `pit_8254`, `rtc_mc146818`, `piix4_power` of `emu_core` |
| Network card | `emu_core::i82574`, an Intel 82574L |
| Serial port | `emu_core::uart_8250` |
| UEFI | OVMF, see [assets](assets/README.md), with its settings in `emu_core::flash_28f` |
| Picture | a picture in the memory that OVMF sets up, 32 bits per pixel |

There is a serial port at 3F8h, whose text `Computer::take_text` returns.

## Tests

`cargo test -p emu_pc64` starts the firmware and a small program from a disk. It needs
virtual machines (`/dev/kvm`, or the Windows Hypervisor Platform), and says "left out"
without them. With `HEMU_TEST_ISO`, it also starts a system from that disc and waits for
"login:" on the serial port: Alpine Linux for virtual machines does that.

## Known limitations

- No sound, and no Secure Boot or TPM (#1279)
- The network reaches the internet through the address translation of `emu_nat`, and not the
  other computers at home or this one. There is no setting for it
- The picture has the size that the firmware has set, at most 1024x768 in OVMF, and no
  acceleration (#1283)
- The DVD drive is on USB at full speed. Linux gets 40 to 70 MB a second from it all the
  same, since nothing waits as long as the real wires would take

## Measured

Alpine Linux 3.25, installed to the disk and started from it, on GitHub's computers with
four cores (2027-01-02). The host itself is 100 %.

| | Linux host | Windows host |
|---|---|---|
| Processor, one core (`openssl speed sha256`) | 95-96 % | 94 % |
| Processor, all cores | 92-96 % | not measured |
| Writing 2 GB to the disk | 85 % or more | 59 % |
| From power on to the login, from the disk | 6.5 s | 9.2 s |

## References

- ACPI specification 6.5, <https://uefi.org/specifications>
- PCI Firmware Specification 3.0
- Intel 3 Series Chipset data sheet (316966) and I/O Controller Hub 9 data sheet (316972)
- EDK2, OvmfPkg (BSD-2-Clause-Patent), <https://github.com/tianocore/edk2>: what the
  firmware looks for
- QEMU, "QEMU Firmware Configuration (fw_cfg) Device",
  <https://www.qemu.org/docs/master/specs/fw_cfg.html>

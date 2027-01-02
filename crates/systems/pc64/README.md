# PC (64-bit)

A PC of today, for 64-bit systems that start with UEFI (#1280). It is not in Hemulator's list of systems yet.

The processors are those of the host, through `crates/hypervisor`, so it runs only on
x86-64 with Linux (KVM) or Windows (Windows Hypervisor Platform). All else is emulated:

| Part | Emulated by |
|------|-------------|
| Disk | `emu_core::nvme` |
| CD and DVD drive, keyboard, pointer | `emu_core::usb`, on the controller `usb::xhci` |
| Interrupts, timer, clock, power | `io_apic`, `pit_8254`, `rtc_mc146818`, `piix4_power` of `emu_core` |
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

- No network, no sound and no Secure Boot or TPM (#1279)
- The picture has the size that the firmware has set, at most 1024x768 in OVMF, and no
  acceleration (#1283)
- The DVD drive is on USB at full speed, about 1 MB a second
- Windows has not been tried as a guest

## References

- ACPI specification 6.5, <https://uefi.org/specifications>
- PCI Firmware Specification 3.0
- Intel 3 Series Chipset data sheet (316966) and I/O Controller Hub 9 data sheet (316972)
- EDK2, OvmfPkg (BSD-2-Clause-Patent), <https://github.com/tianocore/edk2>: what the
  firmware looks for
- QEMU, "QEMU Firmware Configuration (fw_cfg) Device",
  <https://www.qemu.org/docs/master/specs/fw_cfg.html>

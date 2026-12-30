// The motherboard of the machine types with ACPI, for the operating system.
//
// Compile with `iasl -tc -p acpi_dsdt acpi_dsdt.asl` (ACPICA) after a change, and
// commit acpi_dsdt.aml with it. The same with `-D BOARD_440BX -p acpi_dsdt_440bx` makes
// the one for the 440BX, which has an AGP slot and an SMBus. Installed systems have seen this description: a
// change that they would notice belongs to a new machine type.
//
// The addresses are those of `acpi.rs`, `pci.rs` and `bus.rs`.

DefinitionBlock ("acpi_dsdt.aml", "DSDT", 1, "HEMU  ", "HEMUPC  ", 1)
{
    Scope (\_PR)
    {
        Processor (CPU0, 0, 0, 0) {}
    }

    // Off, and no other sleep state
    Name (\_S5, Package () { 0, 0, 0, 0 })

    // The general inputs of the PIIX4 tell which parts there are.
    OperationRegion (GPI, SystemIO, 0x4030, 1)
    Field (GPI, ByteAcc, NoLock, Preserve)
    {
        PS2M, 1,    // PS/2 mouse
        SB16, 1     // Sound Blaster 16
    }

    Scope (\_SB)
    {
        Device (PCI0)
        {
            Name (_HID, EisaId ("PNP0A03"))
            Name (_UID, 0)
            Name (_CRS, ResourceTemplate ()
            {
                WordBusNumber (ResourceProducer, MinFixed, MaxFixed, PosDecode,
                    0, 0, 0xFF, 0, 0x100)
                IO (Decode16, 0x0CF8, 0x0CF8, 1, 8)
                WordIO (ResourceProducer, MinFixed, MaxFixed, PosDecode, EntireRange,
                    0, 0, 0x0CF7, 0, 0x0CF8)
                WordIO (ResourceProducer, MinFixed, MaxFixed, PosDecode, EntireRange,
                    0, 0x0D00, 0xFFFF, 0, 0xF300)
                DWordMemory (ResourceProducer, PosDecode, MinFixed, MaxFixed, Cacheable,
                    ReadWrite, 0, 0x000A0000, 0x000BFFFF, 0, 0x00020000)
                DWordMemory (ResourceProducer, PosDecode, MinFixed, MaxFixed, NonCacheable,
                    ReadWrite, 0, 0xC0000000, 0xFEBFFFFF, 0, 0x3EC00000)
            })

            // As in the routing table of the BIOS
            Name (_PRT, Package ()
            {
#ifdef BOARD_440BX
                Package () { 0x0001FFFF, 0, LNKA, 0 },
                Package () { 0x0001FFFF, 1, LNKB, 0 },
                Package () { 0x0001FFFF, 2, LNKC, 0 },
                Package () { 0x0001FFFF, 3, LNKD, 0 },
#endif
                Package () { 0x0007FFFF, 0, LNKA, 0 },
                Package () { 0x0007FFFF, 1, LNKB, 0 },
                Package () { 0x0007FFFF, 2, LNKC, 0 },
                Package () { 0x0007FFFF, 3, LNKD, 0 },
                Package () { 0x0008FFFF, 0, LNKA, 0 },
                Package () { 0x0008FFFF, 1, LNKB, 0 },
                Package () { 0x0008FFFF, 2, LNKC, 0 },
                Package () { 0x0008FFFF, 3, LNKD, 0 },
                Package () { 0x0009FFFF, 0, LNKB, 0 },
                Package () { 0x0009FFFF, 1, LNKC, 0 },
                Package () { 0x0009FFFF, 2, LNKD, 0 },
                Package () { 0x0009FFFF, 3, LNKA, 0 },
                Package () { 0x000AFFFF, 0, LNKC, 0 },
                Package () { 0x000AFFFF, 1, LNKD, 0 },
                Package () { 0x000AFFFF, 2, LNKA, 0 },
                Package () { 0x000AFFFF, 3, LNKB, 0 },
                Package () { 0x000BFFFF, 0, LNKD, 0 },
                Package () { 0x000BFFFF, 1, LNKA, 0 },
                Package () { 0x000BFFFF, 2, LNKB, 0 },
                Package () { 0x000BFFFF, 3, LNKC, 0 }
            })

#ifdef BOARD_440BX
            // The AGP slot, on a bus of its own
            Device (AGP)
            {
                Name (_ADR, 0x00010000)
                Name (_PRT, Package ()
                {
                    Package () { 0x0000FFFF, 0, LNKA, 0 },
                    Package () { 0x0000FFFF, 1, LNKB, 0 },
                    Package () { 0x0000FFFF, 2, LNKC, 0 },
                    Package () { 0x0000FFFF, 3, LNKD, 0 }
                })
            }

#endif
            Device (ISA)
            {
                Name (_ADR, 0x00070000)
                OperationRegion (PIRQ, PCI_Config, 0x60, 4)
                Field (PIRQ, ByteAcc, NoLock, Preserve)
                {
                    PIRA, 8,
                    PIRB, 8,
                    PIRC, 8,
                    PIRD, 8
                }

                Device (PIC)
                {
                    Name (_HID, EisaId ("PNP0000"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x20, 0x20, 1, 2)
                        IO (Decode16, 0xA0, 0xA0, 1, 2)
                        IRQNoFlags () { 2 }
                    })
                }

                Device (DMAC)
                {
                    Name (_HID, EisaId ("PNP0200"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x00, 0x00, 1, 0x10)
                        IO (Decode16, 0x80, 0x80, 1, 0x10)
                        IO (Decode16, 0xC0, 0xC0, 1, 0x20)
                        DMA (Compatibility, NotBusMaster, Transfer8_16) { 4 }
                    })
                }

                Device (TMR)
                {
                    Name (_HID, EisaId ("PNP0100"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x40, 0x40, 1, 4)
                        IRQNoFlags () { 0 }
                    })
                }

                Device (RTC)
                {
                    Name (_HID, EisaId ("PNP0B00"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x70, 0x70, 1, 2)
                        IRQNoFlags () { 8 }
                    })
                }

                Device (SPKR)
                {
                    Name (_HID, EisaId ("PNP0800"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x61, 0x61, 1, 1)
                    })
                }

                Device (COPR)
                {
                    Name (_HID, EisaId ("PNP0C04"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0xF0, 0xF0, 1, 0x10)
                        IRQNoFlags () { 13 }
                    })
                }

                // Ports of the motherboard that nothing else may use
                Device (SYSR)
                {
                    Name (_HID, EisaId ("PNP0C02"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x92, 0x92, 1, 1)
                        IO (Decode16, 0xB2, 0xB2, 1, 2)
                        IO (Decode16, 0x04D0, 0x04D0, 1, 2)
                        IO (Decode16, 0x4000, 0x4000, 1, 0x40)
#ifdef BOARD_440BX
                        IO (Decode16, 0x5000, 0x5000, 1, 0x10)
#endif
                    })
                }

                Device (KBD)
                {
                    Name (_HID, EisaId ("PNP0303"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x60, 0x60, 1, 1)
                        IO (Decode16, 0x64, 0x64, 1, 1)
                        IRQNoFlags () { 1 }
                    })
                }

                Device (MOU)
                {
                    Name (_HID, EisaId ("PNP0F13"))
                    Method (_STA)
                    {
                        If (PS2M) { Return (0x0F) }
                        Return (0)
                    }
                    Name (_CRS, ResourceTemplate ()
                    {
                        IRQNoFlags () { 12 }
                    })
                }

                Device (FDC0)
                {
                    Name (_HID, EisaId ("PNP0700"))
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x03F2, 0x03F2, 1, 4)
                        IO (Decode16, 0x03F7, 0x03F7, 1, 1)
                        IRQNoFlags () { 6 }
                        DMA (Compatibility, NotBusMaster, Transfer8) { 2 }
                    })
                }

                Device (UAR1)
                {
                    Name (_HID, EisaId ("PNP0501"))
                    Name (_UID, 1)
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x03F8, 0x03F8, 1, 8)
                        IRQNoFlags () { 4 }
                    })
                }

                Device (UAR2)
                {
                    Name (_HID, EisaId ("PNP0501"))
                    Name (_UID, 2)
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x02F8, 0x02F8, 1, 8)
                        IRQNoFlags () { 3 }
                    })
                }

                Device (SND)
                {
                    Name (_HID, EisaId ("PNPB003"))
                    Method (_STA)
                    {
                        If (SB16) { Return (0x0F) }
                        Return (0)
                    }
                    Name (_CRS, ResourceTemplate ()
                    {
                        IO (Decode16, 0x0220, 0x0220, 1, 0x10)
                        IO (Decode16, 0x0330, 0x0330, 1, 2)
                        IO (Decode16, 0x0388, 0x0388, 1, 4)
                        IRQNoFlags () { 5 }
                        DMA (Compatibility, NotBusMaster, Transfer8) { 1 }
                        DMA (Compatibility, NotBusMaster, Transfer16) { 5 }
                    })
                }
            }

            Device (IDE)
            {
                Name (_ADR, 0x00070001)
            }
        }

        // The setting of a register of the PIIX4 as a resource. Bit 7 is off.
        Method (LCRS, 1, Serialized)
        {
            Name (BUFF, ResourceTemplate ()
            {
                IRQ (Level, ActiveLow, Shared) {}
            })
            CreateWordField (BUFF, 1, IRQW)
            If (LNot (And (Arg0, 0x80)))
            {
                ShiftLeft (1, And (Arg0, 0x0F), IRQW)
            }
            Return (BUFF)
        }

        // The setting for a resource
        Method (LSRS, 1)
        {
            CreateWordField (Arg0, 1, IRQW)
            FindSetRightBit (IRQW, Local0)
            If (Local0)
            {
                Return (Decrement (Local0))
            }
            Return (0x80)
        }

        Method (LSTA, 1)
        {
            If (And (Arg0, 0x80)) { Return (0x09) }
            Return (0x0B)
        }

        // The interrupts of the PCI slots, which the PIIX4 can lead to IRQ 10 or 11

        Device (LNKA)
        {
            Name (_HID, EisaId ("PNP0C0F"))
            Name (_UID, 1)
            Name (_PRS, ResourceTemplate ()
            {
                IRQ (Level, ActiveLow, Shared) { 10, 11 }
            })
            Method (_STA) { Return (LSTA (^^PCI0.ISA.PIRA)) }
            Method (_DIS) { Or (^^PCI0.ISA.PIRA, 0x80, ^^PCI0.ISA.PIRA) }
            Method (_CRS) { Return (LCRS (^^PCI0.ISA.PIRA)) }
            Method (_SRS, 1) { Store (LSRS (Arg0), ^^PCI0.ISA.PIRA) }
        }

        Device (LNKB)
        {
            Name (_HID, EisaId ("PNP0C0F"))
            Name (_UID, 2)
            Name (_PRS, ResourceTemplate ()
            {
                IRQ (Level, ActiveLow, Shared) { 10, 11 }
            })
            Method (_STA) { Return (LSTA (^^PCI0.ISA.PIRB)) }
            Method (_DIS) { Or (^^PCI0.ISA.PIRB, 0x80, ^^PCI0.ISA.PIRB) }
            Method (_CRS) { Return (LCRS (^^PCI0.ISA.PIRB)) }
            Method (_SRS, 1) { Store (LSRS (Arg0), ^^PCI0.ISA.PIRB) }
        }

        Device (LNKC)
        {
            Name (_HID, EisaId ("PNP0C0F"))
            Name (_UID, 3)
            Name (_PRS, ResourceTemplate ()
            {
                IRQ (Level, ActiveLow, Shared) { 10, 11 }
            })
            Method (_STA) { Return (LSTA (^^PCI0.ISA.PIRC)) }
            Method (_DIS) { Or (^^PCI0.ISA.PIRC, 0x80, ^^PCI0.ISA.PIRC) }
            Method (_CRS) { Return (LCRS (^^PCI0.ISA.PIRC)) }
            Method (_SRS, 1) { Store (LSRS (Arg0), ^^PCI0.ISA.PIRC) }
        }

        Device (LNKD)
        {
            Name (_HID, EisaId ("PNP0C0F"))
            Name (_UID, 4)
            Name (_PRS, ResourceTemplate ()
            {
                IRQ (Level, ActiveLow, Shared) { 10, 11 }
            })
            Method (_STA) { Return (LSTA (^^PCI0.ISA.PIRD)) }
            Method (_DIS) { Or (^^PCI0.ISA.PIRD, 0x80, ^^PCI0.ISA.PIRD) }
            Method (_CRS) { Return (LCRS (^^PCI0.ISA.PIRD)) }
            Method (_SRS, 1) { Store (LSRS (Arg0), ^^PCI0.ISA.PIRD) }
        }
    }
}

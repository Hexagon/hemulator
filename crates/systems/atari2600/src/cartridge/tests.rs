use super::*;

/// Image in which every byte of a slice of `size` bytes is the slice's number
fn numbered(len: usize, size: usize) -> Vec<u8> {
    (0..len).map(|i| (i / size) as u8).collect()
}

/// A cartridge whose accesses go over the bus as they do in the console
struct Slot(Cartridge);

impl Slot {
    fn new(len: usize, slice: usize, scheme: Scheme) -> Self {
        Self(Cartridge::with_scheme(&numbered(len, slice), scheme))
    }

    fn read(&mut self, addr: u16) -> u8 {
        let val = if addr & 0x1000 != 0 {
            self.0.access(addr & 0x1FFF, 0xAA, false).unwrap_or(0xAA)
        } else {
            0
        };
        self.0.snoop(addr, val, false);
        val
    }

    fn write(&mut self, addr: u16, val: u8) {
        if addr & 0x1000 != 0 {
            self.0.access(addr & 0x1FFF, val, true);
        }
        self.0.snoop(addr, val, true);
    }
}

#[test]
fn sizes_are_checked() {
    assert_eq!(
        Cartridge::new(&[]).unwrap_err(),
        CartridgeError::InvalidSize(0)
    );
    assert!(Cartridge::new(&vec![0; MAX_SIZE + 1]).is_err());
}

#[test]
fn small_images_are_mirrored() {
    let mut rom = vec![0xEA; 0x800];
    rom[0x7FC] = 0x12;
    let c = Cartridge::new(&rom).unwrap();
    assert_eq!(c.scheme(), Scheme::Plain);
    assert_eq!((c.peek(0x17FC), c.peek(0x1FFC)), (Some(0x12), Some(0x12)));
}

#[test]
fn hotspots_select_banks() {
    for (scheme, banks, first) in [
        (Scheme::F8, 2, 0x1FF8),
        (Scheme::F6, 4, 0x1FF6),
        (Scheme::F4, 8, 0x1FF4),
        (Scheme::Fa, 3, 0x1FF8),
        (Scheme::Fa2, 7, 0x1FF5),
        (Scheme::Ef, 16, 0x1FE0),
        (Scheme::Df, 32, 0x1FC0),
        (Scheme::Bf, 64, 0x1F80),
    ] {
        let mut slot = Slot::new(banks * 0x1000, 0x1000, scheme);
        for bank in (0..banks).rev() {
            if bank % 2 == 0 {
                slot.read(0xE000 | (first + bank as u16));
            } else {
                slot.write(0xE000 | (first + bank as u16), 0);
            }
            assert_eq!(slot.read(0x1800), bank as u8, "{scheme:?}");
            assert_eq!(slot.0.current_bank(), bank);
        }
    }
}

#[test]
fn superchip_ram_has_separate_addresses() {
    let mut slot = Slot::new(0x2000, 0x1000, Scheme::F8Ram);
    slot.write(0x1012, 0x34);
    assert_eq!(slot.read(0x1092), 0x34);
    // It stays when the bank changes
    slot.read(0x1FF8);
    assert_eq!(slot.read(0x1092), 0x34);
    // Reading the write address stores what is on the data bus
    slot.read(0x1012);
    assert_eq!(slot.read(0x1092), 0xAA);
}

#[test]
fn commavid_ram() {
    let mut slot = Slot::new(0x800, 0x400, Scheme::CommaVid);
    slot.write(0x1456, 0x78);
    assert_eq!(slot.read(0x1056), 0x78);
    assert_eq!((slot.read(0x1800), slot.read(0x1C00)), (0, 1));
}

#[test]
fn parker_bros_slices() {
    let mut slot = Slot::new(0x2000, 0x400, Scheme::E0);
    slot.read(0x1FE2);
    slot.read(0x1FED);
    slot.read(0x1FF1);
    let shown = [0x1000, 0x1400, 0x1800, 0x1C00].map(|a| slot.read(a));
    // The last slice is fixed
    assert_eq!(shown, [2, 5, 1, 7]);
}

#[test]
fn m_network_rom_and_ram() {
    let mut slot = Slot::new(0x4000, 0x800, Scheme::E7);
    slot.read(0x1FE3);
    assert_eq!((slot.read(0x1000), slot.read(0x1A00)), (3, 7));
    // 1 KB of RAM in place of the ROM
    slot.read(0x1FE7);
    slot.write(0x1123, 0x45);
    assert_eq!(slot.read(0x1523), 0x45);
    // 256 bytes that are always there, in four banks
    slot.read(0x1FE8);
    slot.write(0x1810, 1);
    slot.read(0x1FEB);
    slot.write(0x1810, 2);
    slot.read(0x1FE8);
    assert_eq!(slot.read(0x1910), 1);
}

#[test]
fn activision_follows_calls() {
    let mut slot = Slot::new(0x2000, 0x1000, Scheme::Fe);
    assert_eq!(slot.read(0xF100), 0);
    // JSR $D123 with the high byte read after the stack access
    slot.write(0x01FE, 0x00);
    slot.0.snoop(0xF102, 0xD1, false);
    assert_eq!(slot.read(0xD123), 1);
    slot.read(0x01FE);
    slot.0.snoop(0x01FF, 0xF1, false);
    assert_eq!(slot.read(0xF103), 0);
}

#[test]
fn tigervision_uses_writes_to_the_tia() {
    let mut slot = Slot::new(0x2000, 0x800, Scheme::Tigervision);
    slot.write(0x003F, 2);
    assert_eq!((slot.read(0x1000), slot.read(0x1800)), (2, 3));
    slot.write(0x0085, 1);
    assert_eq!(slot.read(0x1000), 2);

    let mut slot = Slot::new(0x8000, 0x800, Scheme::TigervisionRam);
    slot.write(0x003E, 5);
    slot.write(0x1410, 0x99);
    assert_eq!(slot.read(0x1010), 0x99);
    slot.write(0x003E, 6);
    assert_eq!(slot.read(0x1010), 0);
    slot.write(0x003F, 9);
    assert_eq!(slot.read(0x1010), 9);

    let mut slot = Slot::new(0x4000, 0x400, Scheme::TigervisionPlus);
    slot.write(0x003F, 0xC5);
    slot.write(0x003F, 0x42);
    assert_eq!((slot.read(0x1C00), slot.read(0x1400)), (5, 2));
    slot.write(0x003E, 0x81);
    slot.write(0x1A00, 0x77);
    assert_eq!(slot.read(0x1800), 0x77);
}

#[test]
fn boards_switched_outside_of_the_window() {
    // Scheme, size, accesses and the bank each of them selects
    type Accesses = &'static [(u16, u8)];
    let cases: [(Scheme, usize, Accesses); 7] = [
        (Scheme::Ua, 0x2000, &[(0x0240, 1), (0x0220, 0)]),
        (Scheme::UaSwapped, 0x2000, &[(0x0220, 1), (0x0240, 0)]),
        (Scheme::Econobanking, 0x2000, &[(0x0840, 1), (0x0800, 0)]),
        (Scheme::Fotomania, 0x2000, &[(0x06C0, 1), (0x06A0, 0)]),
        (Scheme::Superbanking, 0x20000, &[(0x081F, 31), (0x0805, 5)]),
        (Scheme::Megacart, 0x10000, &[(0x080C, 12), (0x0803, 3)]),
        (
            Scheme::X07,
            0x10000,
            &[(0x083D, 3), (0x08FD, 15), (0x0000, 14)],
        ),
    ];
    for (scheme, size, accesses) in cases {
        let mut slot = Slot::new(size, 0x1000, scheme);
        for &(addr, bank) in accesses {
            slot.read(addr);
            assert_eq!(slot.read(0x1000), bank, "{scheme:?} ${addr:04X}");
        }
    }
}

#[test]
fn boards_with_their_own_order() {
    let mut slot = Slot::new(0x10000, 0x1000, Scheme::F0);
    let start = slot.read(0x1000);
    slot.read(0x1FF0);
    assert_eq!(slot.read(0x1000), (start + 1) % 16);

    let mut slot = Slot::new(0x4000, 0x1000, Scheme::Jane);
    for (addr, bank) in [(0x1FF1, 1), (0x1FF8, 2), (0x1FF9, 3), (0x1FF0, 0)] {
        slot.read(addr);
        assert_eq!(slot.read(0x1000), bank);
    }

    let mut slot = Slot::new(0x2000, 0x400, Scheme::Wickstead);
    slot.read(0x0032);
    for _ in 0..WICKSTEAD_DELAY {
        slot.read(0x0080);
    }
    let shown = [0x1080, 0x1400, 0x1800, 0x1C00].map(|a| slot.read(a));
    assert_eq!(shown, [4, 5, 6, 7]);
}

#[test]
fn multicart_goes_on_when_the_power_is_turned_on() {
    let mut c = Cartridge::with_scheme(&numbered(0x4000, 0x800), Scheme::Multicart { games: 8 });
    for game in 0..10 {
        assert_eq!(c.peek(0x1000), Some(game % 8));
        assert_eq!(c.peek(0x1800), Some(game % 8));
        c.power_cycle();
    }
}

#[test]
fn starts_in_a_bank_with_a_program() {
    // Only bank 2 has a reset vector
    let mut rom = vec![0; 0x4000];
    rom[0x2000..0x2003].copy_from_slice(&[0x78, 0xD8, 0xA2]);
    rom[0x2FFD] = 0xF0;
    let c = Cartridge::with_scheme(&rom, Scheme::F6);
    assert_eq!(c.current_bank(), 2);
}

/// An image with code in the first bank
fn image(len: usize, code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; len];
    // Differs in the areas where RAM would be
    for bank in rom.chunks_mut(0x1000) {
        bank[..0x80].fill(0xEA);
    }
    rom[0x200..0x200 + code.len()].copy_from_slice(code);
    rom
}

#[test]
fn boards_are_recognized_by_the_code() {
    // LDA absolute with each of the addresses
    let accesses = |addresses: &[u16]| -> Vec<u8> {
        addresses
            .iter()
            .flat_map(|a| [0xAD, *a as u8, (a >> 8) as u8])
            .collect()
    };
    let hotspots = |len, addresses: &[u16]| detect::detect(&image(len, &accesses(addresses)));

    assert_eq!(hotspots(0x2000, &[0xFFF8, 0xFFF9]), Scheme::F8);
    let parker = [0xFFE0, 0xFFE1, 0xFFE8, 0xFFE9, 0xFFF0, 0xFFF1];
    assert_eq!(hotspots(0x2000, &parker), Scheme::E0);
    assert_eq!(hotspots(0x2000, &[0x0220, 0x0240]), Scheme::Ua);
    assert_eq!(hotspots(0x2000, &[0x0800, 0x0840]), Scheme::Econobanking);
    assert_eq!(hotspots(0x4000, &[0xFFF6, 0xFFF9]), Scheme::F6);
    let m_network = [0xFFE0, 0xFFE1, 0xFFE4, 0xFFE8];
    assert_eq!(hotspots(0x4000, &m_network), Scheme::E7);
    assert_eq!(hotspots(0x3000, &[0xFFF8, 0xFFF9]), Scheme::Fa);
    assert_eq!(hotspots(0x8000, &[0xFFF4]), Scheme::F4);
    assert_eq!(hotspots(0x10000, &[0xFFE0, 0xFFE5]), Scheme::Ef);

    // STA $3F with different banks
    let tigervision = [0xA9, 0, 0x85, 0x3F, 0xA9, 1, 0x85, 0x3F];
    assert_eq!(
        detect::detect(&image(0x2000, &tigervision)),
        Scheme::Tigervision
    );
    // STA $F400,X clears a CommaVid cartridge's RAM
    let commavid = [0x9D, 0x00, 0xF4];
    assert_eq!(detect::detect(&image(0x800, &commavid)), Scheme::CommaVid);
    assert_eq!(detect::detect(&image(0x800, &[])), Scheme::Plain);
}

#[test]
fn ram_is_recognized_by_its_area_in_the_dump() {
    let mut rom = image(0x4000, &[0xAD, 0xF6, 0xFF, 0xAD, 0xF9, 0xFF]);
    for bank in rom.chunks_mut(0x1000) {
        bank[..0x100].fill(0xFF);
    }
    assert_eq!(detect::detect(&rom), Scheme::F6Ram);
}

#[test]
fn multicarts_are_recognized_by_their_programs() {
    let mut rom = vec![0; 0x4000];
    for (i, game) in rom.chunks_mut(0x800).enumerate() {
        game[0] = 0x78;
        game[1] = i as u8;
        game[0x7FD] = 0xF0;
    }
    assert_eq!(detect::detect(&rom), Scheme::Multicart { games: 8 });
}

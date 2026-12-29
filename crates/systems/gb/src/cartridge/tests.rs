use super::*;

/// ROM whose banks begin with their number
fn cartridge(kind: u8, banks: usize, ram: u8) -> Cartridge {
    let mut rom = vec![0; banks * ROM_BANK];
    for (n, bank) in rom.chunks_mut(ROM_BANK).enumerate() {
        bank[..2].copy_from_slice(&(n as u16).to_le_bytes());
    }
    rom[0x147] = kind;
    rom[0x149] = ram;
    Cartridge::new(&rom).unwrap()
}

fn bank(cartridge: &Cartridge, address: u16) -> u16 {
    u16::from_le_bytes([cartridge.read_rom(address), cartridge.read_rom(address + 1)])
}

#[test]
fn mbc1_banks() {
    let mut cart = cartridge(0x03, 128, 3);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (0, 1));
    cart.write_rom(0x2000, 0x20);
    cart.write_rom(0x4000, 2);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (0, 0x41));
    cart.write_rom(0x6000, 1);
    assert_eq!(bank(&cart, 0), 0x40);
    cart.write_ram(0xA000, 5);
    assert_eq!(cart.read_ram(0xA000), 0xFF);
    cart.write_rom(0, 0x0A);
    cart.write_ram(0xA000, 5);
    assert_eq!(cart.modified_save().unwrap()[0x4000], 5);
}

#[test]
fn mbc5_has_a_bank_0_and_nine_bits() {
    let mut cart = cartridge(0x1C, 512, 3);
    cart.write_rom(0x2000, 0);
    assert_eq!(bank(&cart, 0x4000), 0);
    cart.write_rom(0x2000, 0x23);
    cart.write_rom(0x3000, 1);
    assert_eq!(bank(&cart, 0x4000), 0x123);
    cart.write_rom(0x4000, 0x08);
    assert!(cart.has_rumbled());
    cart.write_rom(0x4000, 0);
    assert!(cart.has_rumbled(), "earlier in the frame");
    cart.start_frame();
    assert!(!cart.has_rumbled());
}

#[test]
fn mmm01_starts_with_the_menu_at_the_end() {
    let mut rom = vec![0; 32 * ROM_BANK];
    for (n, bank) in rom.chunks_mut(ROM_BANK).enumerate() {
        bank[0] = n as u8;
    }
    rom[30 * ROM_BANK + 0x147] = 0x0B;
    let mut cart = Cartridge::new(&rom).unwrap();
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (30, 31));
    // Four banks from bank 8 on
    cart.write_rom(0x2000, 8);
    cart.write_rom(0x6000, 0x0E << 2);
    cart.write_rom(0x0000, 0x40);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (8, 9));
    cart.write_rom(0x2000, 0x1F);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (8, 11));
}

#[test]
fn save_file_has_the_clock_at_its_end() {
    let mut cart = cartridge(0x10, 4, 3);
    cart.write_rom(0, 0x0A);
    cart.write_rom(0x4000, 0x0A);
    cart.write_ram(0xA000, 12);
    let save = cart.modified_save().unwrap().to_vec();
    assert_eq!((save.len(), save[0x8000 + 8]), (0x8000 + 48, 12));

    let mut cart = cartridge(0x10, 4, 3);
    cart.load_save(&save);
    cart.write_rom(0, 0x0A);
    cart.write_rom(0x4000, 0x0A);
    cart.write_rom(0x6000, 1);
    assert_eq!(cart.read_ram(0xA000), 12);
    assert!(cart.modified_save().is_none());
}

#[test]
fn eeprom_of_a_loaded_state_is_saved() {
    let mut cart = cartridge(0x22, 4, 0);
    cart.load_save(&[7; 256]);
    let state = cart.state();
    cart.set_state(state.clone());
    assert!(cart.modified_save().is_none());

    let mut cart = cartridge(0x22, 4, 0);
    cart.load_save(&[9; 256]);
    cart.set_state(state);
    assert_eq!(cart.modified_save().unwrap(), [7; 256]);
}

#[test]
fn camera_takes_a_picture() {
    let mut cart = cartridge(0xFC, 64, 4);
    cart.write_rom(0, 0x0A);
    cart.write_rom(0x4000, 0x10);
    cart.write_ram(0xA002, 0x10);
    for n in 6..0x36 {
        cart.write_ram(0xA000 + n, 0x40);
    }
    cart.write_ram(0xA000, 1);
    assert_eq!(cart.read_ram(0xA000) & 1, 1);
    cart.run(1 << 20);
    assert_eq!(cart.read_ram(0xA000) & 1, 0);
    cart.write_rom(0x4000, 0);
    let picture: Vec<u8> = (0xA100..0xAF00).map(|n| cart.read_ram(n)).collect();
    assert!(picture.contains(&0) && picture.contains(&0xFF));
}

#[test]
fn state_belongs_to_a_cartridge() {
    let mut cart = cartridge(0x1B, 8, 3);
    cart.write_rom(0x2000, 5);
    let state = cart.state();
    let mut other = cartridge(0x1B, 8, 3);
    assert!(other.set_state(state.clone()));
    assert_eq!(bank(&other, 0x4000), 5);
    assert!(!cartridge(0x03, 8, 3).set_state(state));
}

#[test]
fn rocket_has_two_games_of_256_kb() {
    let mut cart = cartridge(0x99, 32, 2);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (0, 1));
    cart.write_rom(0x2000, 7);
    assert_eq!(bank(&cart, 0x4000), 1, "only one address is connected");
    cart.write_rom(0x3F00, 7);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (0, 7));
    cart.write_rom(0x3FC0, 1);
    assert_eq!((bank(&cart, 0), bank(&cart, 0x4000)), (16, 23));
    cart.write_ram(0xA000, 5);
    assert_eq!(cart.read_ram(0xA000), 5);
}

#[test]
fn sachen_scrambles_the_header_and_chooses_a_game() {
    let mut rom = vec![0; 64 * ROM_BANK];
    for (n, bank) in rom.chunks_mut(ROM_BANK).enumerate() {
        bank[0] = n as u8;
    }
    let logo = [0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B];
    for (n, val) in (0x184..).zip(logo) {
        rom[unlicensed::swap_lines(n)] = val;
    }
    // Line 1 is on line 4; lines 0 and 6 are both set.
    rom[0x151] = 0xC0;
    let mut cart = Cartridge::new(&rom).unwrap();
    assert_eq!(cart.read_rom(0x143), 0xC0);
    assert_eq!(cart.color_flag(), 0xC0);

    let mut write = |address, val| {
        cart.write_rom(address, val);
        (cart.read_rom(0), cart.read_rom(0x4000))
    };
    assert_eq!(write(0x0000, 0x20), (0, 1), "locked");
    assert_eq!(write(0x2000, 0x31), (0, 0x31));
    assert_eq!(write(0x0000, 0x20), (0, 0x31));
    assert_eq!(write(0x4000, 0x38), (0x20, 0x21));
    assert_eq!(write(0x2000, 0x03), (0x20, 0x23));
    assert_eq!(write(0x0000, 0x00), (0x20, 0x23), "locked");
    assert_eq!(write(0x2000, 0x00), (0x20, 0x21));
}

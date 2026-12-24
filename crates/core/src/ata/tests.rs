use super::*;
use crate::optical::Disc;

const GEOMETRY: DiskGeometry = DiskGeometry {
    cylinders: 20,
    heads: 4,
    sectors: 17,
    total: 20 * 4 * 17,
};

/// Disks in memory
struct Disks(Vec<u8>);

impl AtaHost for Disks {
    fn read_sectors(&mut self, _: usize, lba: u32, data: &mut [u8]) -> bool {
        let at = lba as usize * SECTOR;
        data.copy_from_slice(&self.0[at..at + data.len()]);
        true
    }
    fn write_sectors(&mut self, _: usize, lba: u32, data: &[u8]) -> bool {
        let at = lba as usize * SECTOR;
        self.0[at..at + data.len()].copy_from_slice(data);
        true
    }
}

fn disks() -> Disks {
    // Every sector starts with its number
    let mut data = vec![0; GEOMETRY.total as usize * SECTOR];
    for (i, sector) in data.chunks_mut(SECTOR).enumerate() {
        sector[..4].copy_from_slice(&(i as u32).to_le_bytes());
    }
    Disks(data)
}

fn with_disk() -> AtaChannel {
    let mut ata = AtaChannel::new();
    ata.set_disk(0, Some(GEOMETRY));
    ata
}

/// Wait for the interrupt and end it; the status
fn wait(ata: &mut AtaChannel, host: &mut Disks) -> u8 {
    for _ in 0..100_000 {
        if ata.irq() {
            return ata.read(REG_STATUS);
        }
        ata.advance(1000, host);
    }
    panic!("no interrupt, status {:02X}", ata.alternate_status());
}

fn command(ata: &mut AtaChannel, device: u8, lba: [u8; 3], count: u8, command: u8) {
    ata.write(REG_DEVICE, device);
    ata.write(REG_COUNT, count);
    for (i, v) in lba.into_iter().enumerate() {
        ata.write(REG_LBA_LOW + i as u8, v);
    }
    ata.write(REG_STATUS, command);
}

fn read_bytes(ata: &mut AtaChannel, n: usize) -> Vec<u8> {
    (0..n / 2)
        .flat_map(|_| ata.read_data().to_le_bytes())
        .collect()
}

fn sector_number(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

#[test]
fn reads_with_an_interrupt_per_sector() {
    let (mut ata, mut host) = (with_disk(), disks());
    // Cylinder 1, head 2, sector 3
    command(&mut ata, 0xA2, [3, 1, 0], 2, 0x20);
    assert_eq!(ata.alternate_status() & BSY, BSY);
    let first = (4 + 2) * 17 + 2;
    for i in 0..2 {
        assert_eq!(wait(&mut ata, &mut host), DRDY | DSC | DRQ);
        assert_eq!(sector_number(&read_bytes(&mut ata, SECTOR)), first + i);
    }
    assert_eq!(ata.read(REG_STATUS), DRDY | DSC);
    assert_eq!(ata.read(REG_LBA_LOW), 4);
}

#[test]
fn multiple_moves_blocks_of_sectors() {
    let (mut ata, mut host) = (with_disk(), disks());
    command(&mut ata, 0xE0, [100, 0, 0], 6, 0xC4);
    assert_eq!(wait(&mut ata, &mut host) & ERR, ERR, "block size not set");
    command(&mut ata, 0xE0, [0, 0, 0], 4, 0xC6);
    wait(&mut ata, &mut host);
    command(&mut ata, 0xE0, [100, 0, 0], 6, 0xC4);
    wait(&mut ata, &mut host);
    let data = read_bytes(&mut ata, 4 * SECTOR);
    assert_eq!(sector_number(&data[3 * SECTOR..]), 103);
    wait(&mut ata, &mut host);
    let data = read_bytes(&mut ata, 2 * SECTOR);
    assert_eq!(sector_number(&data[SECTOR..]), 105);
    assert_eq!(ata.alternate_status() & (DRQ | BSY), 0);
}

#[test]
fn writes_sectors() {
    let (mut ata, mut host) = (with_disk(), disks());
    command(&mut ata, 0xE0, [10, 0, 0], 2, 0x30);
    // The first sector is taken without an interrupt
    assert!(!ata.irq());
    assert_eq!(ata.alternate_status() & DRQ, DRQ);
    for sector in 0..2u16 {
        for _ in 0..SECTOR / 2 {
            ata.write_data(0xA000 + sector);
        }
        wait(&mut ata, &mut host);
    }
    assert_eq!(ata.alternate_status(), DRDY | DSC);
    assert_eq!(host.0[10 * SECTOR..][..2], [0x00, 0xA0]);
    assert_eq!(host.0[12 * SECTOR - 2..][..2], [0x01, 0xA0]);
    assert_eq!(sector_number(&host.0[12 * SECTOR..]), 12);
}

#[test]
fn addresses_outside_the_disk_fail() {
    let (mut ata, mut host) = (with_disk(), disks());
    let [low, mid, ..] = (GEOMETRY.total - 1).to_le_bytes();
    command(&mut ata, 0xE0, [low, mid, 0], 2, 0x20);
    assert_eq!(wait(&mut ata, &mut host) & ERR, ERR);
    assert_eq!(ata.read(REG_ERROR), IDNF);
    command(&mut ata, 0xA0, [0, 0, 0], 1, 0x20);
    assert_eq!(wait(&mut ata, &mut host) & ERR, ERR, "sector 0");
}

#[test]
fn identify_tells_the_geometry() {
    let (mut ata, mut host) = (with_disk(), disks());
    command(&mut ata, 0xA0, [0, 0, 0], 0, 0xEC);
    wait(&mut ata, &mut host);
    let data = read_bytes(&mut ata, 512);
    let word = |i: usize| u16::from_le_bytes([data[2 * i], data[2 * i + 1]]);
    assert_eq!((word(1), word(3), word(6)), (20, 4, 17));
    assert_eq!(word(60) as u32, GEOMETRY.total);
    assert_eq!(&data[54..58], b"EHUM", "text has swapped bytes");
}

#[test]
fn control_register_stops_interrupts_and_resets() {
    let (mut ata, mut host) = (with_disk(), disks());
    ata.write_control(0x02);
    command(&mut ata, 0xE0, [0, 0, 0], 1, 0x20);
    ata.advance(1_000_000, &mut host);
    assert!(!ata.irq());
    assert_eq!(ata.alternate_status() & DRQ, DRQ);
    ata.write_control(0x06);
    assert_eq!(ata.alternate_status(), BSY);
    ata.write_control(0x00);
    assert_eq!(ata.alternate_status(), DRDY | DSC);
    let signature: Vec<u8> = (REG_COUNT..=REG_LBA_HIGH).map(|r| ata.read(r)).collect();
    assert_eq!(signature, [1, 1, 0, 0]);
}

#[test]
fn missing_drives() {
    let mut ata = with_disk();
    ata.write(REG_DEVICE, 0xB0);
    assert_eq!(ata.read(REG_STATUS), 0);
    assert_eq!(AtaChannel::new().read(REG_STATUS), 0xFF);
}

// ----------------------------------------------------------------------
// CD-ROM
// ----------------------------------------------------------------------

/// A data track of 20 sectors and an audio track of 75 with 1 second pregap
fn mixed_disc() -> Disc {
    let cue = "FILE \"d\" BINARY\n TRACK 01 MODE1/2048\n INDEX 01 00:00:00\n\
               FILE \"a\" BINARY\n TRACK 02 AUDIO\n PREGAP 00:01:00\n INDEX 01 00:00:00\n";
    Disc::from_cue(cue, |name| {
        Ok(Box::new(if name == "d" {
            (0..20u8).flat_map(|i| vec![i; 2048]).collect()
        } else {
            [0x00, 0x10, 0x00, 0xF0].repeat(75 * 588)
        }))
    })
    .unwrap()
}

fn with_cdrom() -> AtaChannel {
    let mut ata = AtaChannel::new();
    ata.set_cdrom(0);
    ata.cdrom_mut(0).unwrap().set_disc(Some(mixed_disc()));
    // The first command reports the new disc
    let mut host = Disks(Vec::new());
    assert_eq!(packet(&mut ata, &mut host, &[0x00], &[]), Err((6, 0x28)));
    ata
}

/// Run a packet command: its data, or sense key and code
fn packet(
    ata: &mut AtaChannel,
    host: &mut Disks,
    bytes: &[u8],
    send: &[u8],
) -> Result<Vec<u8>, (u8, u8)> {
    packet_limited(ata, host, bytes, send, 0x8000).map(|parts| parts.concat())
}

fn packet_limited(
    ata: &mut AtaChannel,
    host: &mut Disks,
    bytes: &[u8],
    send: &[u8],
    limit: u16,
) -> Result<Vec<Vec<u8>>, (u8, u8)> {
    let [low, high] = limit.to_le_bytes();
    command(ata, 0xA0, [0, low, high], 0, 0xA0);
    assert_eq!(ata.read(REG_COUNT) & 3, REASON_COMMAND);
    let mut p = [0; 12];
    p[..bytes.len()].copy_from_slice(bytes);
    for word in p.chunks(2) {
        ata.write_data(u16::from_le_bytes([word[0], word[1]]));
    }
    let mut parts = Vec::new();
    loop {
        let status = wait(ata, host);
        let size = u16::from_le_bytes([ata.read(REG_LBA_MID), ata.read(REG_LBA_HIGH)]) as usize;
        match (status & DRQ != 0, ata.read(REG_COUNT) & 3) {
            (true, REASON_TO_HOST) => parts.push(read_bytes(ata, size.next_multiple_of(2))),
            (true, 0) => {
                for word in send.chunks(2) {
                    ata.write_data(u16::from_le_bytes([word[0], word[1]]));
                }
            }
            (false, 3) if status & ERR == 0 => return Ok(parts),
            (false, 3) => {
                let key = ata.read(REG_ERROR) >> 4;
                if bytes[0] == 0x03 {
                    return Err((key, 0));
                }
                let sense = packet(ata, host, &[0x03, 0, 0, 0, 18], &[]).unwrap();
                assert_eq!(sense[2], key);
                return Err((key, sense[12]));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_cdrom_drive_is_recognized() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    command(&mut ata, 0xA0, [0, 0, 0], 0, 0xEC);
    assert_eq!(wait(&mut ata, &mut host) & ERR, ERR);
    let signature: Vec<u8> = (REG_COUNT..=REG_LBA_HIGH).map(|r| ata.read(r)).collect();
    assert_eq!(signature, [1, 1, 0x14, 0xEB]);
    command(&mut ata, 0xA0, [0, 0, 0], 0, 0xA1);
    wait(&mut ata, &mut host);
    assert_eq!(read_bytes(&mut ata, 512)[..2], [0xC0, 0x85]);
}

#[test]
fn read_in_parts_of_the_byte_count() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    let read = [0x28, 0, 0, 0, 0, 5, 0, 0, 3];
    let parts = packet_limited(&mut ata, &mut host, &read, &[], 2048).unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2], vec![7; 2048]);
    let parts = packet_limited(&mut ata, &mut host, &read, &[], 512).unwrap();
    assert_eq!(parts.len(), 12);
    assert_eq!(parts[11], vec![7; 512]);
    let parts = packet_limited(&mut ata, &mut host, &read, &[], 0xFFFE).unwrap();
    assert_eq!(parts.len(), 1);
}

#[test]
fn errors_leave_sense_data() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    // Data from an audio track, sectors after the end, unknown command
    let audio = [0x28, 0, 0, 0, 0, 100, 0, 0, 1];
    assert_eq!(packet(&mut ata, &mut host, &audio, &[]), Err((5, 0x64)));
    let after = [0x28, 0, 0, 1, 0, 0, 0, 0, 1];
    assert_eq!(packet(&mut ata, &mut host, &after, &[]), Err((5, 0x21)));
    assert_eq!(packet(&mut ata, &mut host, &[0xF0], &[]), Err((5, 0x20)));
    ata.cdrom_mut(0).unwrap().set_disc(None);
    assert_eq!(packet(&mut ata, &mut host, &[0x00], &[]), Err((6, 0x28)));
    assert_eq!(packet(&mut ata, &mut host, &[0x00], &[]), Err((2, 0x3A)));
}

#[test]
fn table_of_contents() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    let toc = [0x43, 2, 0, 0, 0, 0, 0, 0, 0xFF];
    let data = packet(&mut ata, &mut host, &toc, &[]).unwrap();
    assert_eq!(data[..4], [0, 26, 1, 2]);
    assert_eq!(data[4..12], [0, 0x14, 1, 0, 0, 0, 2, 0]);
    // After 20 sectors and the pregap
    assert_eq!(data[12..20], [0, 0x10, 2, 0, 0, 0, 3, 20]);
    assert_eq!(data[20..28], [0, 0x10, 0xAA, 0, 0, 0, 4, 20]);
}

#[test]
fn plays_audio() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    let play = [0x47, 0, 0, 0, 3, 20, 0, 4, 20];
    packet(&mut ata, &mut host, &play, &[]).unwrap();
    let position = [0x42, 2, 0x40, 1, 0, 0, 0, 0, 16];
    ata.advance(500_000_000, &mut host);
    let q = packet(&mut ata, &mut host, &position, &[]).unwrap();
    assert_eq!((q[1], q[6]), (0x11, 2));
    assert_eq!(q[8..12], [0, 0, 3, 57]);
    assert_eq!(q[12..16], [0, 0, 0, 37]);
    let cd = ata.cdrom_mut(0).unwrap();
    assert_eq!(cd.audio_frame(), [0x1000, -0x1000]);

    // Pause, resume, end
    packet(&mut ata, &mut host, &[0x4B], &[]).unwrap();
    ata.advance(1_000_000_000, &mut host);
    let q = packet(&mut ata, &mut host, &position, &[]).unwrap();
    assert_eq!((q[1], q[11]), (0x12, 57));
    packet(&mut ata, &mut host, &[0x4B, 0, 0, 0, 0, 0, 0, 0, 1], &[]).unwrap();
    ata.advance(1_000_000_000, &mut host);
    let q = packet(&mut ata, &mut host, &position, &[]).unwrap();
    assert_eq!(q[1], 0x13);
}

#[test]
fn mode_select_sets_the_volume() {
    let (mut ata, mut host) = (with_cdrom(), Disks(Vec::new()));
    let sense = [0x5A, 0, 0x0E, 0, 0, 0, 0, 0, 24];
    let mut page = packet(&mut ata, &mut host, &sense, &[]).unwrap();
    assert_eq!((page.len(), page[8], page[17]), (24, 0x0E, 0xFF));
    page[17] = 0x80;
    page[19] = 0;
    let select = [0x55, 0x10, 0, 0, 0, 0, 0, 0, 24];
    packet(&mut ata, &mut host, &select, &page).unwrap();
    assert_eq!(packet(&mut ata, &mut host, &sense, &[]).unwrap(), page);
    packet(&mut ata, &mut host, &[0x48, 0, 0, 0, 2, 0, 0, 2], &[]).unwrap();
    ata.advance(1_000_000, &mut host);
    assert_eq!(ata.cdrom_mut(0).unwrap().audio_frame(), [0x0808, 0]);
}

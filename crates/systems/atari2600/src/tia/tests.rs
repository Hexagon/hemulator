use super::*;

const BACKGROUND: u8 = 0x10;
const HMM0: u8 = reg::HMP0 + 2;

struct Bench(Tia);

impl Bench {
    /// Player and missile 0, player and missile 1, and playfield and ball
    /// have the colors $20, $30 and $40.
    fn new() -> Self {
        let mut b = Self(Tia::new(Standard::Ntsc));
        for (register, val) in [
            (reg::COLUP0, 0x20),
            (reg::COLUP1, 0x30),
            (reg::COLUPF, 0x40),
            (reg::COLUBK, BACKGROUND),
        ] {
            b.0.write(register, val);
        }
        b.line();
        b
    }

    /// Run to CPU cycle `cycle` of the line and write a register then.
    fn write_at(&mut self, cycle: u32, register: u8, val: u8) -> &mut Self {
        while self.0.clock() as u32 != cycle * 3 {
            self.0.tick();
        }
        self.0.write(register, val);
        self
    }

    fn write(&mut self, register: u8, val: u8) -> &mut Self {
        self.0.write(register, val);
        (0..3).for_each(|_| {
            self.0.tick();
        });
        self
    }

    /// Finish the line and return it.
    fn line(&mut self) -> [u8; LINE_WIDTH] {
        while !self.0.tick() {}
        *self.0.line()
    }

    /// Columns of the next line that have a color
    fn columns(&mut self, color: u8) -> Vec<usize> {
        self.line();
        self.columns_now(color)
    }

    fn columns_now(&mut self, color: u8) -> Vec<usize> {
        let line = self.line();
        (0..LINE_WIDTH).filter(|&x| line[x] == color).collect()
    }
}

#[test]
fn playfield_bits_and_reflection() {
    let mut b = Bench::new();
    b.write(reg::PF0, 0x10)
        .write(reg::PF1, 0x80)
        .write(reg::PF2, 0x80);
    let left: Vec<usize> = (0..4).chain(16..20).chain(76..80).collect();
    let repeated: Vec<usize> = left.iter().flat_map(|&x| [x, x + 80]).collect();
    let mut shown = b.columns(0x40);
    let sort = |mut v: Vec<usize>| {
        v.sort_unstable();
        v
    };
    assert_eq!(shown, sort(repeated));
    b.write(reg::CTRLPF, CTRL_REFLECT);
    shown = b.columns(0x40);
    let mirrored = left.iter().flat_map(|&x| [x, 159 - x]).collect();
    assert_eq!(shown, sort(mirrored));
}

#[test]
fn position_resets() {
    // A strobe at cycle 40 is at column 52
    for (strobe, enable, color, column) in [
        (reg::RESP0, (reg::GRP0, 0x80), 0x20, 57),
        (reg::RESM1, (reg::ENAM1, 2), 0x30, 56),
        (reg::RESBL, (reg::ENABL, 2), 0x40, 56),
    ] {
        let mut b = Bench::new();
        b.write(enable.0, enable.1).write_at(40, strobe, 0);
        assert_eq!(b.columns(color), [column]);
        // In horizontal blank the object ends up at the left edge
        b.write_at(10, strobe, 0);
        let left = if strobe == reg::RESP0 { 3 } else { 2 };
        assert_eq!(b.columns(color), [left]);
    }
}

#[test]
fn copies_and_sizes() {
    let mut b = Bench::new();
    b.write(reg::GRP0, 0x80).write_at(30, reg::RESP0, 0);
    let x = 27;
    for (nusiz, columns) in [
        (0, vec![x]),
        (1, vec![x, x + 16]),
        (2, vec![x, x + 32]),
        (3, vec![x, x + 16, x + 32]),
        (4, vec![x, x + 64]),
        (5, vec![x + 1, x + 2]),
        (6, vec![x, x + 32, x + 64]),
        (7, vec![x + 1, x + 2, x + 3, x + 4]),
    ] {
        b.write_at(5, reg::NUSIZ0, nusiz);
        assert_eq!(b.columns(0x20), columns, "NUSIZ {nusiz}");
    }

    b.write(reg::GRP0, 0)
        .write(reg::NUSIZ0, 0x30)
        .write(reg::ENAM0, 2);
    b.write_at(30, reg::RESM0, 0);
    assert_eq!(b.columns(0x20), (26..34).collect::<Vec<_>>());
    b.write(reg::CTRLPF, 0x20).write(reg::ENABL, 2);
    b.write_at(50, reg::RESBL, 0);
    assert_eq!(b.columns(0x40), (86..90).collect::<Vec<_>>());
}

#[test]
fn reflected_and_delayed_graphics() {
    let mut b = Bench::new();
    b.write(reg::GRP0, 0xC1).write_at(30, reg::RESP0, 0);
    assert_eq!(b.columns(0x20), [27, 28, 34]);
    b.write(reg::REFP0, 8);
    assert_eq!(b.columns(0x20), [27, 33, 34]);
    // The old graphics are loaded by writes to the other player
    b.write(reg::VDELP0, 1);
    assert_eq!(b.columns(0x20), [0usize; 0]);
    b.write(reg::GRP1, 0);
    assert_eq!(b.columns(0x20), [27, 33, 34]);
}

/// Column of missile 0 after HMOVE at `cycle`, relative to the one before
fn motion(cycle: u32, hmm0: u8) -> i32 {
    let mut b = Bench::new();
    b.write(reg::ENAM0, 2).write_at(50, reg::RESM0, 0);
    let before = b.columns(0x20)[0] as i32;
    b.write(HMM0, hmm0);
    b.line();
    b.write_at(cycle, reg::HMOVE, 0);
    b.line();
    b.columns(0x20)[0] as i32 - before
}

#[test]
fn hmove_after_wsync() {
    for val in -8..8 {
        assert_eq!(motion(3, (val as u8) << 4), -val);
    }
}

#[test]
fn hmove_at_other_times() {
    // In the visible part of the line the clocks do not add up
    for cycle in 21..55 {
        assert_eq!(motion(cycle, 0x70), 0, "cycle {cycle}");
    }
    // At its end, the objects move without the longer horizontal blank
    let left = [-9, -9, -10, -11, -12, -12, -13, -14, -15, -15];
    for (cycle, distance) in (65..).zip(left) {
        assert_eq!(motion(cycle, 0x70), distance, "cycle {cycle}");
    }
    assert_eq!((motion(70, 0x80), motion(75, 0x80)), (0, 8));
    assert_eq!(motion(75, 0x70), -7);
}

#[test]
fn hmove_blanks_the_left_edge() {
    let mut b = Bench::new();
    b.write_at(3, reg::HMOVE, 0);
    assert_eq!(b.columns_now(BLACK), (0..8).collect::<Vec<_>>());
    b.write_at(20, reg::HMOVE, 0);
    assert_eq!(b.columns_now(BLACK).len(), 8);
    b.write_at(21, reg::HMOVE, 0);
    assert_eq!(b.columns_now(BLACK), [0usize; 0]);
}

#[test]
fn motion_changed_during_hmove() {
    let mut b = Bench::new();
    b.write(reg::ENAM0, 2).write_at(50, reg::RESM0, 0);
    // The counter never meets the new value, so the missile keeps moving
    b.write(HMM0, 0x70);
    b.line();
    b.write_at(3, reg::HMOVE, 0).write_at(24, HMM0, 0x60);
    b.line();
    let column = |b: &mut Bench| {
        b.line();
        b.0.inspect().missile_x[0] as i32
    };
    let (first, second) = (column(&mut b), column(&mut b));
    assert_eq!((first - second).rem_euclid(160), 17);
    // Until the next HMOVE
    b.write_at(3, reg::HMOVE, 0);
    column(&mut b);
    assert_eq!(column(&mut b), column(&mut b));
}

#[test]
fn missile_locked_to_player() {
    for (nusiz, middle) in [(0, 4), (5, 7), (7, 11)] {
        let mut b = Bench::new();
        b.write(reg::NUSIZ0, nusiz).write_at(40, reg::RESP0, 0);
        b.write_at(5, reg::ENAM0, 2).write(reg::RESMP0, 2);
        assert_eq!(b.columns(0x20), [0usize; 0], "hidden while locked");
        b.write_at(5, reg::RESMP0, 0);
        // The missile is relative to a player of normal size
        assert_eq!(b.columns(0x20), [57 + middle], "NUSIZ {nusiz}");
    }
}

#[test]
fn collisions() {
    let mut b = Bench::new();
    b.write(reg::GRP0, 0xFF)
        .write(reg::ENABL, 2)
        .write(reg::PF1, 0xFF);
    b.write_at(35, reg::RESP0, 0).write_at(36, reg::RESBL, 0);
    b.line();
    b.write(reg::CXCLR, 0);
    let all = |b: &Bench| -> [u8; 8] { std::array::from_fn(|i| b.0.read(i as u8, 0)) };
    assert_eq!(all(&b), [0; 8]);
    b.line();
    // CXP0FB: playfield and ball, and CXBLPF
    assert_eq!(all(&b), [0, 0, 0xC0, 0, 0, 0, 0x80, 0]);
    // The other bits keep what was on the bus
    assert_eq!(b.0.read(2, 0x2A), 0xEA);
    assert_eq!(b.0.read(6, 0x6A), 0xEA);
    assert_eq!(b.0.read(7, 0x2A), 0x2A);
}

#[test]
fn priority_and_score_mode() {
    let mut b = Bench::new();
    b.write(reg::PF1, 0xFF).write(reg::GRP1, 0xFF);
    // Player 1 on top of the playfield
    b.write_at(35, reg::RESP1, 0);
    let x = 42;
    b.line();
    assert_eq!(b.line()[x], 0x30);
    b.write(reg::CTRLPF, CTRL_PRIORITY);
    assert_eq!(b.line()[x], 0x40);
    // Score mode makes the left half a part of player 0
    b.write(reg::CTRLPF, CTRL_SCORE);
    let line = b.line();
    assert_eq!((line[x], line[20], line[100]), (0x20, 0x20, 0x30));
}

#[test]
fn vertical_blank_is_black_and_without_collisions() {
    let mut b = Bench::new();
    b.write(reg::PF1, 0xFF).write(reg::ENABL, 2);
    b.write_at(35, reg::RESBL, 0).write(reg::VBLANK, 2);
    b.line();
    b.write(reg::CXCLR, 0);
    assert_eq!(b.line(), [BLACK; LINE_WIDTH]);
    assert_eq!(b.0.read(6, 0), 0);
}

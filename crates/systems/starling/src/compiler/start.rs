//! The parts of the library that are written in assembly: the start, the interrupts, and
//! what has to be fast. The rest is in `library/*.s16`.
//!
//! Functions whose name begins with `__` are not for games. Those for arithmetic take
//! their numbers in `D0` and `D1`, and only change `D0`, `D1`, `A0` and `A1`.

use super::asm::*;
use super::builtins::NONE;
use super::codegen::Symbols;
use super::layout::*;
use crate::bus::RAM_START;

/// The stack is at the end of the RAM.
const STACK_TOP: u32 = 0x100_0000;

/// Functions that the rest of the library calls like its own
pub const ASSEMBLY: [&str; 19] = [
    "__span",
    "__glyph",
    "__fill",
    "__clear",
    "__copy",
    "__video",
    "__sprites",
    "__pieces",
    "__sprite",
    "__mulf_c",
    "__divf_c",
    "__past_end",
    "__sqrt",
    "__stack",
    "__wait",
    "__restart",
    "__interrupts",
    "__halt",
    "__udiv",
];

const VDC: u32 = 0x80_0000;
/// Register numbers of the HuC6270
const DATA: i32 = 2;
/// Bits of its status
const RASTER: u8 = 2;
const VBLANK: u8 = 5;

struct Start<'a> {
    asm: &'a mut Asm,
    symbols: &'a mut Symbols,
}

pub fn write(asm: &mut Asm, symbols: &mut Symbols) {
    let mut start = Start { asm, symbols };
    start.begin();
    start.interrupts();
    start.faults();
    start.arithmetic();
    start.lists();
    start.drawing();
    start.video();
}

impl Start<'_> {
    fn name(&mut self, name: &str) -> Label {
        if let Some(label) = self.symbols.get(name) {
            return *label;
        }
        let label = self.asm.label();
        self.symbols.insert(name.into(), label);
        label
    }

    /// Begin a function.
    fn function(&mut self, name: &str) {
        self.asm.align();
        let label = self.name(name);
        self.asm.bind(label);
    }

    fn call(&mut self, name: &str) {
        let label = self.name(name);
        self.asm.call(label);
    }

    fn begin(&mut self) {
        self.function("__start");
        let a = &mut *self.asm;
        a.set_status(0x2700);
        a.lea(Abs(RAM_START), 0);
        a.mov(L, Imm(0), D(0));
        a.mov(W, Imm(((STACK_TOP - RAM_START) / 16 - 1) as i32), D(1));
        let clear = a.mark();
        for _ in 0..4 {
            a.mov(L, D(0), Inc(0));
        }
        a.dbra(1, clear);
        self.call("__set_variables");
        self.call("__run");

        // Go to the page of the ROM that was chosen, and begin again there. The library is
        // at the same place on every page.
        self.function("__restart");
        self.asm.set_status(0x2700);
        self.asm.reset();
        self.asm.mov(L, Abs(0), A(SP));
        self.asm.mov(L, Abs(4), A(0));
        self.asm.jmp(At(0));

        self.function("__interrupts");
        self.asm.set_status(0x2000);
        self.asm.rts();

        self.function("__halt");
        let here = self.asm.mark();
        self.asm.stop(0x2000);
        self.asm.branch(Cond::Always, here);

        // Wait until the picture has got what is ready.
        self.function("__wait");
        let here = self.asm.mark();
        self.asm.stop(0x2000);
        self.asm.tst(W, Abs(READY));
        self.asm.branch(Cond::Ne, here);
        self.asm.rts();

        self.function("__stack");
        self.asm.mov(L, A(SP), D(0));
        self.asm.rts();
    }

    fn interrupts(&mut self) {
        const SAVED: u16 = 0x0301;
        // The next strip of the drawing layer: A1 is the one that begins now. The chip asks
        // for it a line before, and reads the registers between the two lines. The interrupt
        // of a chip comes early enough that they must not be written at once: the
        // line for the next strip goes first.
        self.function("__next_strip");
        let a = &mut *self.asm;
        a.mov(L, Abs(NEXT_STRIP), A(1));
        a.mov(L, Abs(DRAW_CHIP), A(0));
        self.write_strip();
        self.asm.rts();

        // The first strip, from the top of the picture
        self.function("__first_strip");
        let a = &mut *self.asm;
        a.mov(L, Abs(STRIPS), A(1));
        a.mov(L, Abs(DRAW_CHIP), A(0));
        self.write_strip();
        self.asm.rts();

        // Notify the game of cartridge/GSU interrupts without changing its registers.
        // Lua handlers run later in the normal game loop; a native C callback (RTS)
        // may acknowledge an expansion device immediately. Video keeps its own vectors.
        for (level, name) in [(2, "__expansion_irq"), (3, "__gsu_irq")] {
            self.function(name);
            let done = self.asm.label();
            let a = &mut self.asm;
            a.push_all(0x7fff);
            if level == 3 {
                a.mov(B, Abs(0x600031), D(0)); // acknowledge STOP
            }
            let slot = level - 2;
            a.op(Op::Add, W, Imm(1), Abs(IRQ_COUNTS + slot * 2));
            a.mov(L, Abs(IRQ_NATIVE + slot * 4), A(0));
            a.mov(L, A(0), D(0));
            a.tst(L, D(0));
            a.branch(Cond::Eq, done);
            a.jsr(At(0));
            a.bind(done);
            a.pop_all(0x7fff);
            a.rte();
        }

        self.function("__video2");
        let done = self.asm.label();
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.mov(W, Abs(VDC + 0x10), D(0));
        a.btst(RASTER, D(0));
        a.branch(Cond::Eq, done);
        self.call("__next_strip");
        self.asm.bind(done);
        self.asm.pop_all(SAVED);
        self.asm.rte();

        self.function("__vblank");
        let (field, only_strip) = (self.asm.label(), self.asm.label());
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.mov(W, Abs(VDC), D(0));
        a.btst(VBLANK, D(0));
        a.branch(Cond::Ne, field);
        a.btst(RASTER, D(0));
        a.branch(Cond::Eq, only_strip);
        self.call("__next_strip");
        self.asm.bind(only_strip);
        self.asm.pop_all(SAVED);
        self.asm.rte();
        self.asm.bind(field);
        self.asm.pop_all(SAVED);

        let late = self.asm.label();
        let done = self.asm.label();
        let a = &mut *self.asm;
        a.push_all(!0x8000);
        a.op(Op::Add, L, Imm(1), Abs(FIELDS));
        a.tst(W, Abs(READY));
        a.branch(Cond::Eq, late);
        a.mov(L, Abs(NEW_STRIPS), Abs(STRIPS));
        self.call("__first_strip");
        let a = &mut *self.asm;
        // The map moves one picture late, since the sprites do as well.
        a.mov(L, Abs(MAP_CHIP), A(0));
        for (n, register) in [(0, 7), (2, 8)] {
            a.mov(W, Imm(register), At(0));
            a.mov(W, Abs(OLD_B + n), Off(2, 0));
        }
        a.mov(L, Abs(SCROLL_B), Abs(OLD_B));
        for (chip, from, port) in [(0, SPRITES_A, 0x100), (0x10, SPRITES_B, 0x200)] {
            a.mov(W, Imm(0), Abs(VDC + chip));
            a.mov(W, Imm(SPRITE_TABLE), Abs(VDC + chip + 2));
            a.mov(W, Imm(DATA), Abs(VDC + chip));
            a.lea(Abs(from), 0);
            a.lea(Abs(VDC + port), 1);
            // 8 registers at a time
            a.mov(L, Imm(15), D(0));
            a.mov(L, D(0), A(6));
            let next = a.mark();
            a.load_all(Inc(0), 0x00FF);
            a.store_all(0x00FF, At(1));
            a.op(Op::Sub, L, Imm(1), A(6));
            a.mov(L, A(6), D(0));
            a.branch(Cond::Pl, next);
        }
        a.clr(W, Abs(READY));
        a.clr(W, Abs(LATE));
        a.branch(Cond::Always, done);
        // The program is not ready yet. After five seconds it is stuck.
        a.bind(late);
        // It can be writing to a chip, so the strips only begin again if there are some.
        let no_strips = a.label();
        a.mov(L, Abs(STRIPS), A(1));
        a.tst(W, Off(STRIP, 1));
        a.branch(Cond::Eq, no_strips);
        self.call("__first_strip");
        let a = &mut *self.asm;
        a.bind(no_strips);
        a.op(Op::Add, W, Imm(1), Abs(LATE));
        a.op(Op::Cmp, W, Imm(300), Abs(LATE));
        a.branch(Cond::Ne, done);
        a.mov(L, Off(15 * 4 + 2, SP), D(0));
        a.mov(L, D(0), PUSH);
        a.mov(L, Imm(FAULT_LOOP), PUSH);
        self.call("__fault");
        self.asm.bind(done);
        self.asm.pop_all(0x7FFF);
        self.asm.rte();
    }

    /// Move the drawing layer as the strip at A1 says, and tell the chip at A0 where the
    /// one after it begins
    fn write_strip(&mut self) {
        let a = &mut *self.asm;
        for (register, word) in [(6, STRIP), (8, 4), (7, 2)] {
            a.mov(W, Imm(register), At(0));
            a.mov(W, Off(word, 1), Off(2, 0));
        }
        a.lea(Off(STRIP, 1), 1);
        a.mov(L, A(1), Abs(NEXT_STRIP));
        a.mov(W, Abs(CHOSEN), At(0));
    }

    /// Choose a register of the chip with the drawing layer, whose address is in A0.
    fn choose(&mut self, register: i32) {
        self.asm.mov(W, Imm(register), Abs(CHOSEN));
        self.asm.mov(W, Imm(register), At(0));
    }

    fn faults(&mut self) {
        // Exceptions with the address in their frame
        for (name, number, offset) in [
            ("__bus_error", FAULT_OTHER, 10),
            ("__address_error", FAULT_NIL, 10),
            ("__illegal", FAULT_OTHER, 2),
            ("__zero_exception", FAULT_ZERO, 2),
        ] {
            self.function(name);
            self.asm.set_status(0x2700);
            self.asm.mov(L, Off(offset, SP), D(0));
            if offset == 10 {
                // After such an error the processor is one word further.
                self.asm.op(Op::Sub, L, Imm(2), D(0));
            }
            self.asm.mov(L, D(0), PUSH);
            self.asm.mov(L, Imm(number), PUSH);
            self.call("__fault");
        }
        for (name, number) in [
            ("__zero", FAULT_ZERO),
            ("__stack_full", FAULT_STACK),
            ("__past_end", FAULT_LIST),
        ] {
            self.function(name);
            self.asm.pea(Abs(0));
            self.asm.mov(L, Imm(number), PUSH);
            self.call("__fault");
        }
    }

    fn arithmetic(&mut self) {
        // D0 = D0 * D1, the lower 32 bits
        self.function("__mul");
        let long = self.asm.label();
        let a = &mut *self.asm;
        a.mov(W, D(0), A(0));
        a.op(Op::Cmp, L, D(0), A(0));
        a.branch(Cond::Ne, long);
        a.mov(W, D(1), A(0));
        a.op(Op::Cmp, L, D(1), A(0));
        a.branch(Cond::Ne, long);
        a.muls(D(1), 0);
        a.rts();
        a.bind(long);
        a.mov(L, D(2), PUSH);
        a.mov(L, D(3), PUSH);
        a.mov(L, D(0), D(2));
        a.swap(2);
        a.mulu(D(1), 2);
        a.mov(L, D(1), D(3));
        a.swap(3);
        a.mulu(D(0), 3);
        a.op(Op::Add, W, D(3), D(2));
        a.swap(2);
        a.clr(W, D(2));
        a.mulu(D(1), 0);
        a.op(Op::Add, L, D(2), D(0));
        a.mov(L, POP, D(3));
        a.mov(L, POP, D(2));
        a.rts();

        // The same for two numbers with 16 bits behind the point. The library calls it with
        // the numbers on the stack, too.
        self.function("__mulf_c");
        self.asm.mov(L, Off(4, SP), D(0));
        self.asm.mov(L, Off(8, SP), D(1));
        self.function("__mulf");
        let a = &mut *self.asm;
        let (general, second, above, below) = (a.label(), a.label(), a.label(), a.label());
        // Shorter if one of them is from -1 to 1, such as all of `sin`. Its upper word is
        // 0 or -1 then.
        a.swap(1);
        a.tst(W, D(1));
        a.branch(Cond::Eq, above);
        a.op(Op::Cmp, W, Imm(-1), D(1));
        a.branch(Cond::Eq, below);
        a.swap(1);
        a.swap(0);
        a.tst(W, D(0));
        a.branch(Cond::Eq, second);
        a.op(Op::Cmp, W, Imm(-1), D(0));
        a.branch(Cond::Ne, general);
        a.exg(D(0), D(1));
        a.bind(below);
        // x * (y - 1) = x * y - x
        a.clr(W, D(1));
        a.swap(1);
        a.mov(L, D(0), PUSH);
        let part = a.label();
        a.call(part);
        a.op(Op::Sub, L, POP, D(0));
        a.rts();
        a.bind(second);
        a.exg(D(0), D(1));
        a.bind(above);
        a.swap(1);
        // D0 times the lower word of D1. The upper word is 0.
        a.bind(part);
        a.mov(L, D(2), PUSH);
        a.mov(L, D(0), D(2));
        a.swap(2);
        a.mulu(D(1), 0);
        a.clr(W, D(0));
        a.swap(0);
        let positive = a.label();
        a.tst(W, D(2));
        a.branch(Cond::Pl, positive);
        a.swap(1);
        a.op(Op::Sub, L, D(1), D(0));
        a.swap(1);
        a.bind(positive);
        a.mulu(D(1), 2);
        a.op(Op::Add, L, D(2), D(0));
        a.mov(L, POP, D(2));
        a.rts();

        a.bind(general);
        a.swap(0);
        a.push_all(0x003C);
        // As a*b without signs, corrected for each negative number
        a.mov(L, D(0), D(2));
        a.mov(L, D(1), D(3));
        a.swap(2);
        a.swap(3);
        // Middle parts
        a.mov(L, D(2), D(4));
        a.mulu(D(1), 4);
        a.mov(L, D(3), D(5));
        a.mulu(D(0), 5);
        let (x, y) = (a.label(), a.label());
        a.tst(W, D(2));
        a.branch(Cond::Pl, x);
        a.swap(4);
        a.op(Op::Sub, W, D(1), D(4));
        a.swap(4);
        a.bind(x);
        a.tst(W, D(3));
        a.branch(Cond::Pl, y);
        a.swap(5);
        a.op(Op::Sub, W, D(0), D(5));
        a.swap(5);
        a.bind(y);
        a.op(Op::Add, L, D(5), D(4));
        // Lowest part, with rounding down
        a.mulu(D(1), 0);
        a.clr(W, D(0));
        a.swap(0);
        a.op(Op::Add, L, D(4), D(0));
        a.muls(D(3), 2);
        a.swap(2);
        a.clr(W, D(2));
        a.op(Op::Add, L, D(2), D(0));
        a.pop_all(0x003C);
        a.rts();

        // Division without signs: D0 = D0 / D1, and the rest in D1
        self.function("__udiv32");
        let a = &mut *self.asm;
        let (long, small, next, no) = (a.label(), a.label(), a.label(), a.label());
        a.op(Op::Cmp, L, Imm(0x1_0000), D(1));
        a.branch(Cond::Cc, long);
        // The divisor has 16 bits: two steps
        a.mov(L, D(2), PUSH);
        a.mov(L, Imm(0), D(2));
        a.swap(0);
        a.mov(W, D(0), D(2));
        a.branch(Cond::Eq, small);
        a.divu(D(1), 2);
        a.mov(W, D(2), D(0));
        a.bind(small);
        a.swap(0);
        a.mov(W, D(0), D(2));
        a.divu(D(1), 2);
        a.mov(W, D(2), D(0));
        a.clr(W, D(2));
        a.swap(2);
        a.mov(L, D(2), D(1));
        a.mov(L, POP, D(2));
        a.rts();
        a.bind(long);
        a.push_all(0x001C);
        a.mov(L, D(1), D(3));
        a.mov(L, D(0), D(1));
        a.clr(W, D(1));
        a.swap(1);
        a.swap(0);
        a.clr(W, D(0));
        a.mov(L, Imm(15), D(4));
        a.bind(next);
        a.op(Op::Add, L, D(0), D(0));
        a.addx(L, 1, 1);
        a.op(Op::Cmp, L, D(3), D(1));
        a.branch(Cond::Cs, no);
        a.op(Op::Sub, L, D(3), D(1));
        a.op(Op::Add, L, Imm(1), D(0));
        a.bind(no);
        a.dbra(4, next);
        a.pop_all(0x001C);
        a.rts();

        self.function("__udiv");
        self.asm.mov(L, Off(4, SP), D(0));
        self.asm.mov(L, Off(8, SP), D(1));
        self.call("__udiv32");
        self.asm.rts();

        // Rounds to 0
        self.function("__div");
        self.signed_division("__udiv32");

        // (D0 << 16) / D1, rounds to 0
        self.function("__divf_c");
        self.asm.mov(L, Off(4, SP), D(0));
        self.asm.mov(L, Off(8, SP), D(1));
        self.function("__divf");
        self.signed_division("__udivf");
        self.function("__udivf");
        let a = &mut *self.asm;
        let (long, big) = (a.label(), a.label());
        a.op(Op::Cmp, L, Imm(0x1_0000), D(0));
        a.branch(Cond::Cc, long);
        a.swap(0);
        a.clr(W, D(0));
        let short = self.name("__udiv32");
        let a = &mut *self.asm;
        a.jmp(At32(short, 0));
        a.bind(long);
        a.op(Op::Cmp, L, Imm(0x1_0000), D(1));
        a.branch(Cond::Cc, big);
        // The divisor has 16 bits: a step for each word
        a.mov(L, D(2), PUSH);
        a.mov(L, Imm(0), D(2));
        a.swap(0);
        a.mov(W, D(0), D(2));
        a.divu(D(1), 2);
        a.swap(0);
        a.mov(W, D(0), D(2));
        a.divu(D(1), 2);
        a.mov(W, D(2), D(0));
        a.swap(0);
        a.clr(W, D(2));
        a.divu(D(1), 2);
        a.mov(W, D(2), D(0));
        a.mov(L, POP, D(2));
        a.rts();

        // Long division with 16-bit digits. The divisor is moved up until its highest bit
        // is set, by D6 bits. Then a digit guessed from its upper word is at most 2 too big.
        a.bind(big);
        a.push_all(0x007C);
        let (near, more, ready, digit) = (a.label(), a.label(), a.label(), a.label());
        a.mov(L, Imm(0), D(6));
        a.op(Op::Cmp, L, Imm(0x100_0000), D(1));
        a.branch(Cond::Cc, near);
        a.shift(Shift::Lsl, L, Imm(8), 1);
        a.mov(L, Imm(8), D(6));
        a.bind(near);
        a.tst(L, D(1));
        a.branch(Cond::Mi, ready);
        a.bind(more);
        a.op(Op::Add, W, Imm(1), D(6));
        a.op(Op::Add, L, D(1), D(1));
        a.branch(Cond::Pl, more);
        a.bind(ready);
        a.mov(L, D(1), D(3));
        a.swap(3);
        // The first 32 bits in D2, and the next 16 in D0
        a.mov(L, D(0), D(2));
        a.shift(Shift::Lsl, L, D(6), 0);
        a.neg(W, D(6));
        a.op(Op::Add, W, Imm(16), D(6));
        a.shift(Shift::Lsr, L, D(6), 2);
        a.call(digit);
        a.mov(W, D(4), D(6));
        a.swap(6);
        a.clr(W, D(0));
        a.call(digit);
        a.mov(W, D(4), D(6));
        a.mov(L, D(6), D(0));
        a.pop_all(0x007C);
        a.rts();

        // (D2, D0 as a word) / D1: the digit in D4, and what is left in D2
        a.bind(digit);
        let (most, fits, fix, right) = (a.label(), a.label(), a.label(), a.label());
        a.mov(L, D(2), D(4));
        a.divu(D(3), 4);
        a.branch(Cond::Vs, most);
        a.mov(L, D(4), D(2));
        a.bind(fits);
        a.mov(W, D(0), D(2));
        a.mov(W, D(4), D(5));
        a.mulu(D(1), 5);
        a.op(Op::Sub, L, D(5), D(2));
        a.branch(Cond::Cc, right);
        a.bind(fix);
        a.op(Op::Sub, W, Imm(1), D(4));
        a.op(Op::Add, L, D(1), D(2));
        a.branch(Cond::Cc, fix);
        a.bind(right);
        a.rts();
        // The biggest digit. What is left after it can have 17 bits, and is right then.
        a.bind(most);
        a.mov(L, Imm(-1), D(4));
        a.mov(L, Imm(0), D(5));
        a.mov(W, D(3), D(5));
        a.op(Op::And, L, Imm(0xFFFF), D(2));
        a.op(Op::Add, L, D(5), D(2));
        a.swap(2);
        // The 17th bit is in the lower word now.
        a.tst(W, D(2));
        a.branch(Cond::Eq, fits);
        a.mov(W, D(0), D(2));
        a.mov(W, D(4), D(5));
        a.mulu(D(1), 5);
        a.op(Op::Sub, L, D(5), D(2));
        a.rts();

        // Rounds down
        self.function("__floor_div");
        self.floor_division(true);
        // What is left has the sign of the divisor.
        self.function("__mod");
        self.floor_division(false);

        // The square root of a number with 16 bits behind the point
        self.function("__sqrt");
        let a = &mut *self.asm;
        let (next, no, none) = (a.label(), a.label(), a.label());
        a.mov(L, Off(4, SP), D(0));
        a.branch(Cond::Le, none);
        a.push_all(0x003C);
        a.mov(L, Imm(0), D(1));
        a.mov(L, Imm(0x4000_0000), D(2));
        a.mov(L, Imm(23), D(4));
        a.bind(next);
        a.mov(L, D(1), D(3));
        a.op(Op::Add, L, D(2), D(3));
        a.op(Op::Cmp, L, D(3), D(0));
        a.branch(Cond::Cs, no);
        a.op(Op::Sub, L, D(3), D(0));
        a.mov(L, D(3), D(1));
        a.op(Op::Add, L, D(2), D(1));
        a.bind(no);
        a.op(Op::Add, L, D(0), D(0));
        a.shift(Shift::Lsr, L, Imm(1), 2);
        a.dbra(4, next);
        a.shift(Shift::Lsr, L, Imm(8), 1);
        a.mov(L, D(1), D(0));
        a.pop_all(0x003C);
        a.rts();
        a.bind(none);
        a.mov(L, Imm(0), D(0));
        a.rts();

        // The one of three numbers that is in the middle
        self.function("__mid");
        let a = &mut *self.asm;
        let (sorted, low, high) = (a.label(), a.label(), a.label());
        a.mov(L, Off(4, SP), D(0));
        a.mov(L, Off(12, SP), D(1));
        a.op(Op::Cmp, L, D(1), D(0));
        a.branch(Cond::Le, sorted);
        a.exg(D(0), D(1));
        a.bind(sorted);
        a.mov(L, Off(8, SP), A(0));
        a.op(Op::Cmp, L, D(0), A(0));
        a.branch(Cond::Le, low);
        a.op(Op::Cmp, L, D(1), A(0));
        a.branch(Cond::Ge, high);
        a.mov(L, A(0), D(0));
        a.bind(low);
        a.rts();
        a.bind(high);
        a.mov(L, D(1), D(0));
        a.rts();
    }

    fn signed_division(&mut self, division: &str) {
        let zero = self.name("__zero");
        let division = self.name(division);
        let a = &mut *self.asm;
        let (x, y, done, positive) = (a.label(), a.label(), a.label(), a.label());
        a.tst(L, D(1));
        a.branch(Cond::Ne, positive);
        a.jmp(At32(zero, 0));
        a.bind(positive);
        a.mov(L, D(2), PUSH);
        a.mov(L, D(0), D(2));
        a.op(Op::Eor, L, D(1), D(2));
        a.tst(L, D(0));
        a.branch(Cond::Pl, x);
        a.neg(L, D(0));
        a.bind(x);
        a.tst(L, D(1));
        a.branch(Cond::Pl, y);
        a.neg(L, D(1));
        a.bind(y);
        a.call(division);
        a.tst(L, D(2));
        a.branch(Cond::Pl, done);
        a.neg(L, D(0));
        a.bind(done);
        a.mov(L, POP, D(2));
        a.rts();
    }

    fn floor_division(&mut self, gives_quotient: bool) {
        let zero = self.name("__zero");
        let division = self.name("__udiv32");
        let a = &mut *self.asm;
        let (fine, x, y, same, exact) = (a.label(), a.label(), a.label(), a.label(), a.label());
        a.tst(L, D(1));
        a.branch(Cond::Ne, fine);
        a.jmp(At32(zero, 0));
        a.bind(fine);
        a.push_all(0x001C);
        a.mov(L, D(0), D(2));
        a.mov(L, D(1), D(3));
        a.mov(L, D(1), D(4));
        a.branch(Cond::Pl, x);
        a.neg(L, D(1));
        a.neg(L, D(4));
        a.bind(x);
        a.tst(L, D(0));
        a.branch(Cond::Pl, y);
        a.neg(L, D(0));
        a.bind(y);
        a.call(division);
        // With different signs, a rest means one step further down.
        a.op(Op::Eor, L, D(3), D(2));
        a.branch(Cond::Pl, same);
        a.tst(L, D(1));
        a.branch(Cond::Eq, exact);
        a.op(Op::Add, L, Imm(1), D(0));
        a.op(Op::Sub, L, D(1), D(4));
        a.mov(L, D(4), D(1));
        a.bind(exact);
        a.neg(L, D(0));
        a.bind(same);
        if !gives_quotient {
            let positive = a.label();
            a.mov(L, D(1), D(0));
            a.tst(L, D(3));
            a.branch(Cond::Pl, positive);
            a.neg(L, D(0));
            a.bind(positive);
        }
        a.pop_all(0x001C);
        a.rts();
    }

    fn lists(&mut self) {
        // Place D0 of the list A0 becomes D1. The one after the last makes it longer.
        self.function("__set");
        let past = self.name("__past_end");
        let add = self.name("__add");
        let a = &mut *self.asm;
        let (outside, wrong) = (a.label(), a.label());
        a.op(Op::Sub, L, Imm(1), D(0));
        a.op(Op::Cmp, L, At(0), D(0));
        a.branch(Cond::Cc, outside);
        a.mov(L, Off(8, 0), A(0));
        a.shift(Shift::Lsl, L, Imm(2), 0);
        a.mov(L, D(1), Index(0, 0, 0));
        a.rts();
        a.bind(outside);
        a.branch(Cond::Ne, wrong);
        a.mov(L, Imm(NONE), PUSH);
        a.mov(L, D(1), PUSH);
        a.mov(L, A(0), PUSH);
        a.call(add);
        a.lea(Off(12, SP), SP);
        a.rts();
        a.bind(wrong);
        a.jmp(At32(past, 0));

        // copy(from, to, count of words)
        self.function("__copy");
        let a = &mut *self.asm;
        let (next, test, done) = (a.label(), a.label(), a.label());
        a.mov(L, Off(4, SP), A(0));
        a.mov(L, Off(8, SP), A(1));
        a.mov(L, Off(12, SP), D(0));
        a.branch(Cond::Always, test);
        a.bind(next);
        a.mov(L, Inc(0), Inc(1));
        a.bind(test);
        a.op(Op::Sub, L, Imm(2), D(0));
        a.branch(Cond::Pl, next);
        // An odd one is left.
        a.btst(0, D(0));
        a.branch(Cond::Eq, done);
        a.mov(W, At(0), At(1));
        a.bind(done);
        a.rts();

        // sprite(n, line, column, picture, look): a sprite in the list of this frame
        self.function("__sprite");
        let a = &mut *self.asm;
        a.mov(W, Off(6, SP), D(0));
        a.shift(Shift::Lsl, W, Imm(3), 0);
        a.lea(Abs(SPRITES), 0);
        a.op(Op::Add, W, D(0), A(0));
        a.mov(W, Off(10, SP), D(0));
        a.op(Op::Add, W, Imm(64), D(0));
        a.mov(W, D(0), Inc(0));
        a.mov(W, Off(14, SP), D(0));
        a.op(Op::Add, W, Imm(32), D(0));
        a.mov(W, D(0), Inc(0));
        a.mov(W, Off(18, SP), D(0));
        a.op(Op::Add, W, D(0), D(0));
        a.op(Op::Add, W, Imm(512), D(0));
        a.mov(W, D(0), Inc(0));
        a.mov(W, Off(22, SP), Inc(0));
        a.rts();

        // pieces(to, layer, first picture, x, line, look): the pieces of a layer as sprites,
        // from `to` down. x is less than the width. Gives where the last one is.
        self.function("__pieces");
        let a = &mut *self.asm;
        let (next, empty, inside) = (a.label(), a.label(), a.label());
        a.push_all(0x00FC);
        a.mov(L, Off(28, SP), A(1));
        a.mov(L, Off(32, SP), A(0));
        // The bytes of the flags in D7, the sprite words of a piece in D3
        a.mov(L, Imm(0), D(7));
        a.mov(W, Inc(0), D(7));
        a.mov(L, Imm(0), D(3));
        a.mov(W, Inc(0), D(3));
        a.op(Op::Add, W, D(3), D(3));
        a.mov(L, D(3), D(4));
        a.mulu(D(7), 4);
        a.op(Op::Add, W, D(7), D(7));
        a.mov(L, A(0), D(5));
        a.op(Op::Add, L, D(7), D(5));
        // The first piece, and how much of it is outside
        a.mov(L, Off(40, SP), D(0));
        a.mov(W, D(0), D(1));
        a.shift(Shift::Lsr, W, Imm(5), 0);
        a.mov(W, D(0), D(2));
        a.mulu(D(3), 2);
        a.op(Op::Add, W, D(0), D(0));
        a.op(Op::Add, W, D(0), A(0));
        a.op(Op::And, W, Imm(31), D(1));
        a.mov(L, Off(44, SP), D(0));
        a.op(Op::Add, W, Imm(64), D(0));
        a.swap(0);
        a.mov(W, Imm(32), D(0));
        a.op(Op::Sub, W, D(1), D(0));
        a.mov(L, D(0), D(1));
        // Pictures are two words of a sprite, and those of sprites begin at 512.
        a.mov(L, Off(36, SP), D(0));
        a.op(Op::Add, W, D(0), D(0));
        a.op(Op::Add, W, Imm(512), D(0));
        a.op(Op::Add, W, D(0), D(2));
        a.swap(2);
        a.mov(W, Off(50, SP), D(2));
        a.swap(3);
        a.swap(4);
        a.bind(next);
        a.tst(W, Inc(0));
        a.branch(Cond::Eq, empty);
        // Half of the table is for layers.
        a.op(Op::Cmp, L, Imm(SPRITES as i32 + 512), A(1));
        a.branch(Cond::Ls, empty);
        a.mov(L, D(2), Dec(1));
        a.mov(L, D(1), Dec(1));
        a.bind(empty);
        a.op(Op::Add, L, D(3), D(2));
        a.op(Op::Cmp, L, A(0), D(5));
        a.branch(Cond::Ne, inside);
        a.op(Op::Sub, L, D(7), A(0));
        a.op(Op::Sub, L, D(4), D(2));
        a.bind(inside);
        a.op(Op::Add, W, Imm(32), D(1));
        a.op(Op::Cmp, W, Imm(288), D(1));
        a.branch(Cond::Cs, next);
        a.mov(L, A(1), D(0));
        a.pop_all(0x00FC);
        a.rts();

        // video(from, data port, count of words): the port stays the same
        self.function("__video");
        let a = &mut *self.asm;
        let (next, test) = (a.label(), a.label());
        a.mov(L, Off(4, SP), A(0));
        a.mov(L, Off(8, SP), A(1));
        a.mov(L, Off(12, SP), D(0));
        a.branch(Cond::Always, test);
        a.bind(next);
        a.mov(W, Inc(0), At(1));
        a.bind(test);
        a.op(Op::Sub, L, Imm(1), D(0));
        a.branch(Cond::Pl, next);
        a.rts();
    }

    /// Get the words of a color for four planes in D6 and D7: both bytes of a word are a
    /// plane. The color is in D5.
    fn color_words(&mut self) {
        let a = &mut *self.asm;
        for (low, register) in [(0u8, 6u8), (2, 7)] {
            a.mov(L, Imm(0), D(register));
            for (bit, val) in [(low, 0x00FF), (low + 1, 0xFF00)] {
                let no = a.label();
                a.btst(bit, D(5));
                a.branch(Cond::Eq, no);
                a.op(Op::Or, W, Imm(val), D(register));
                a.bind(no);
            }
        }
    }

    /// Give the cell with its number in D4 the row of the color in D5, if it is another.
    /// Jumps to `skip` if nothing has to be drawn. Uses D0, A0 and A3.
    fn cell_row(&mut self, skip: Label) {
        let a = &mut *self.asm;
        let (erase, same) = (a.label(), a.label());
        // Another drawing than the letter that `print` remembers
        a.mov(L, D(4), D(0));
        a.op(Op::Add, L, D(0), D(0));
        a.op(Op::Add, L, D(0), D(0));
        a.lea(Abs(LETTERS), 3);
        a.clr(L, Index(0, 3, 0));
        a.lea(Abs(CELLS), 3);
        a.op(Op::Add, L, D(4), A(3));
        a.mov(W, D(5), D(0));
        a.op(Op::And, W, Imm(15), D(0));
        a.branch(Cond::Eq, erase);
        a.mov(L, D(5), D(0));
        a.shift(Shift::Lsr, B, Imm(4), 0);
        a.op(Op::Or, B, Imm(0x80), D(0));
        a.op(Op::Cmp, B, At(3), D(0));
        a.branch(Cond::Eq, same);
        a.mov(B, D(0), At(3));
        // The cells of the video chip: the row in the upper four bits, and the tile
        a.shift(Shift::Lsl, W, Imm(8), 0);
        a.shift(Shift::Lsl, W, Imm(4), 0);
        a.op(Op::Or, W, D(4), D(0));
        a.op(Op::Add, W, Imm(FIRST_TILE), D(0));
        a.mov(L, Abs(DRAW_CHIP), A(0));
        self.choose(0);
        self.asm.mov(W, D(4), Off(2, 0));
        self.choose(DATA);
        let a = &mut *self.asm;
        a.mov(W, D(0), Off(2, 0));
        a.branch(Cond::Always, same);
        a.bind(erase);
        a.tst(B, At(3));
        a.branch(Cond::Eq, skip);
        a.bind(same);
    }

    fn drawing(&mut self) {
        // span(x1, x2, y, color): a line in the picture, from left to right
        self.function("__span");
        const SAVED: u16 = 0x3CFC;
        let at = |n: i16| Off(10 * 4 + 4 + 4 * n, SP);
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.mov(L, at(3), D(5));
        self.color_words();
        let a = &mut *self.asm;
        a.mov(L, at(2), D(4));
        a.mov(W, D(4), D(3));
        a.op(Op::And, W, Imm(7), D(3));
        // Cell = y / 8 * 32 + x / 8
        a.shift(Shift::Lsr, W, Imm(3), 4);
        a.shift(Shift::Lsl, W, Imm(5), 4);
        a.mov(L, at(0), D(0));
        a.mov(L, D(0), D(2));
        a.shift(Shift::Lsr, W, Imm(3), 0);
        a.op(Op::Add, W, D(0), D(4));
        a.mov(L, at(1), D(1));
        a.shift(Shift::Lsr, W, Imm(3), 1);
        a.op(Op::Sub, W, D(0), D(1));
        a.mov(L, D(1), A(5));
        // The mask of the first cell in D2
        a.op(Op::And, W, Imm(7), D(2));
        a.mov(L, Imm(0xFF), D(0));
        a.shift(Shift::Lsr, B, D(2), 0);
        a.mov(L, D(0), D(2));
        let (next, last, skip, done) = (a.label(), a.label(), a.label(), a.label());
        a.bind(next);
        a.mov(L, A(5), D(0));
        a.branch(Cond::Ne, last);
        // The last cell: cut off what is right of x2.
        a.mov(L, at(1), D(1));
        a.not(W, D(1));
        a.op(Op::And, W, Imm(7), D(1));
        a.mov(L, Imm(0xFF), D(0));
        a.shift(Shift::Lsl, B, D(1), 0);
        a.op(Op::And, B, D(0), D(2));
        a.bind(last);
        self.cell_row(skip);
        let a = &mut *self.asm;
        // Both bytes of D2 are the mask, and D1 is the opposite.
        a.mov(W, D(2), D(0));
        a.shift(Shift::Lsl, W, Imm(8), 0);
        a.op(Op::Or, W, D(0), D(2));
        a.mov(W, D(2), D(1));
        a.not(W, D(1));
        // The memory of the cell: 32 bytes each
        a.mov(L, D(4), D(0));
        a.shift(Shift::Lsl, L, Imm(4), 0);
        a.op(Op::Add, W, D(3), D(0));
        a.mov(W, D(0), A(4));
        a.op(Op::Add, L, D(0), D(0));
        a.op(Op::Add, L, Imm(TILES as i32), D(0));
        a.mov(L, D(0), A(2));
        a.mov(L, Abs(DRAW_CHIP), A(0));
        for (offset, color) in [(0i16, 6u8), (16, 7)] {
            self.choose(0);
            let a = &mut *self.asm;
            a.lea(Off(FIRST_WORD as i16 + offset / 2, 4), 3);
            a.mov(W, A(3), Off(2, 0));
            self.choose(DATA);
            let a = &mut *self.asm;
            a.mov(W, D(color), D(0));
            a.op(Op::And, W, D(2), D(0));
            a.op(Op::And, W, D(1), Off(offset, 2));
            a.op(Op::Or, W, Off(offset, 2), D(0));
            a.mov(W, D(0), Off(offset, 2));
            a.mov(W, D(0), Off(2, 0));
        }
        let a = &mut *self.asm;
        a.bind(skip);
        a.op(Op::Add, W, Imm(1), D(4));
        a.mov(L, Imm(0xFF), D(2));
        a.mov(L, A(5), D(0));
        a.branch(Cond::Eq, done);
        a.op(Op::Sub, L, Imm(1), A(5));
        a.branch(Cond::Always, next);
        a.bind(done);
        a.pop_all(SAVED);
        a.rts();

        // glyph(cell, address of 8 bytes, color): a letter over what is there
        self.function("__glyph");
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.mov(L, at(2), D(5));
        self.color_words();
        self.asm.mov(L, at(0), D(4));
        let skip = self.asm.label();
        self.cell_row(skip);
        let a = &mut *self.asm;
        a.mov(L, at(1), A(1));
        a.mov(L, D(4), D(0));
        a.shift(Shift::Lsl, L, Imm(5), 0);
        a.op(Op::Add, L, Imm(TILES as i32), D(0));
        a.mov(L, D(0), A(2));
        a.mov(L, Imm(7), D(3));
        let next = a.mark();
        a.mov(L, Imm(0), D(2));
        a.mov(B, Inc(1), D(2));
        a.mov(W, D(2), D(0));
        a.shift(Shift::Lsl, W, Imm(8), 0);
        a.op(Op::Or, W, D(0), D(2));
        a.mov(W, D(2), D(1));
        a.not(W, D(1));
        for (offset, color) in [(0i16, 6u8), (16, 7)] {
            a.mov(W, D(color), D(0));
            a.op(Op::And, W, D(2), D(0));
            a.op(Op::And, W, D(1), Off(offset, 2));
            a.op(Op::Or, W, D(0), Off(offset, 2));
        }
        a.op(Op::Add, L, Imm(2), A(2));
        a.dbra(3, next);
        a.op(Op::Sub, L, Imm(16), A(2));
        self.show_cell();
        self.asm.bind(skip);
        self.asm.pop_all(SAVED);
        self.asm.rts();

        // fill(cell, count, color): whole cells beside each other
        self.function("__fill");
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.mov(L, at(2), D(5));
        self.color_words();
        let a = &mut *self.asm;
        for register in [6, 7] {
            a.mov(W, D(register), D(0));
            a.swap(register);
            a.mov(W, D(0), D(register));
        }
        a.mov(L, at(0), D(4));
        a.mov(L, at(1), D(3));
        a.op(Op::Sub, L, Imm(1), D(3));
        let (next, skip) = (a.mark(), a.label());
        self.cell_row(skip);
        let a = &mut *self.asm;
        a.mov(L, D(4), D(0));
        a.shift(Shift::Lsl, L, Imm(5), 0);
        a.op(Op::Add, L, Imm(TILES as i32), D(0));
        a.mov(L, D(0), A(2));
        a.mov(L, D(0), A(0));
        for register in [6, 7] {
            for _ in 0..4 {
                a.mov(L, D(register), Inc(0));
            }
        }
        self.show_cell();
        let a = &mut *self.asm;
        a.bind(skip);
        a.op(Op::Add, W, Imm(1), D(4));
        a.dbra(3, next);
        a.pop_all(SAVED);
        a.rts();

        // Erase everything that was drawn.
        self.function("__clear");
        let a = &mut *self.asm;
        a.push_all(SAVED);
        a.lea(Abs(CELLS), 1);
        a.lea(Abs(TILES), 2);
        a.mov(L, Imm(0), D(4));
        a.mov(L, Imm(0), D(5));
        let next = a.mark();
        let clean = a.label();
        a.tst(B, Inc(1));
        a.branch(Cond::Eq, clean);
        a.clr(B, Off(-1, 1));
        a.mov(L, D(4), D(0));
        a.op(Op::Add, L, D(0), D(0));
        a.op(Op::Add, L, D(0), D(0));
        a.lea(Abs(LETTERS), 0);
        a.mov(L, D(5), Index(0, 0, 0));
        for n in 0..8 {
            a.mov(L, D(5), Off(n * 4, 2));
        }
        self.show_cell();
        let a = &mut *self.asm;
        a.bind(clean);
        a.lea(Off(32, 2), 2);
        a.op(Op::Add, W, Imm(1), D(4));
        a.op(Op::Cmp, W, Imm(896), D(4));
        a.branch(Cond::Ne, next);
        a.pop_all(SAVED);
        a.rts();
    }

    /// Copy the 32 bytes at A2 to the tile of the cell D4. Changes D0, D1 and A0.
    fn show_cell(&mut self) {
        let a = &mut *self.asm;
        a.mov(W, D(4), D(0));
        a.shift(Shift::Lsl, W, Imm(4), 0);
        a.op(Op::Add, W, Imm(FIRST_WORD), D(0));
        a.mov(L, Abs(DRAW_CHIP), A(0));
        self.choose(0);
        self.asm.mov(W, D(0), Off(2, 0));
        self.choose(DATA);
        let a = &mut *self.asm;
        a.lea(Off(2, 0), 0);
        for n in 0..16 {
            a.mov(W, Off(n * 2, 2), At(0));
        }
    }

    fn video(&mut self) {
        // strip(line, x, y): most programs begin at the top, so it goes behind the others.
        self.function("strip");
        let (no, between) = (self.asm.label(), self.name("__strip_between"));
        let a = &mut *self.asm;
        a.mov(L, Off(4, SP), D(0));
        a.branch(Cond::Eq, between);
        a.op(Op::Cmp, L, Imm(223), D(0));
        a.branch(Cond::Hi, no);
        a.mov(L, Abs(STRIPS_END), A(0));
        a.op(Op::Add, W, Imm(63), D(0));
        a.op(Op::Cmp, W, Off(-STRIP, 0), D(0));
        a.branch(Cond::Ls, between);
        a.mov(W, D(0), Inc(0));
        a.mov(W, Off(10, SP), Inc(0));
        a.op(Op::Sub, W, Imm(64), D(0));
        a.op(Op::Add, W, Off(14, SP), D(0));
        a.mov(W, D(0), Inc(0));
        a.mov(L, A(0), Abs(STRIPS_END));
        a.bind(no);
        a.rts();

        // sprites(count, bits for those of the first chip): the last 64 go to the first chip
        // and those before them to the second one. The first sprite of a chip is over the
        // others, so the order turns.
        self.function("__sprites");
        let a = &mut *self.asm;
        a.push_all(0x001C);
        a.mov(L, Off(16, SP), D(2));
        a.mov(L, Off(20, SP), D(4));
        a.mov(L, D(2), D(0));
        a.shift(Shift::Lsl, L, Imm(3), 0);
        a.op(Op::Add, L, Imm(SPRITES as i32), D(0));
        a.mov(L, D(0), A(0));
        for table in [SPRITES_A, SPRITES_B] {
            let (next, empty, clear, done) = (a.label(), a.label(), a.label(), a.label());
            a.lea(Abs(table), 1);
            a.mov(L, Imm(64), D(3));
            a.bind(next);
            a.tst(L, D(2));
            a.branch(Cond::Eq, empty);
            a.op(Op::Sub, L, Imm(8), A(0));
            a.mov(L, At(0), Inc(1));
            a.mov(L, Off(4, 0), D(0));
            a.op(Op::Or, W, D(4), D(0));
            a.mov(L, D(0), Inc(1));
            a.op(Op::Sub, L, Imm(1), D(2));
            a.op(Op::Sub, L, Imm(1), D(3));
            a.branch(Cond::Ne, next);
            a.branch(Cond::Always, done);
            a.bind(empty);
            a.bind(clear);
            // Those after the last one of the frame before are empty already.
            a.tst(W, At(1));
            a.branch(Cond::Eq, done);
            a.clr(L, Inc(1));
            a.clr(L, Inc(1));
            a.op(Op::Sub, L, Imm(1), D(3));
            a.branch(Cond::Ne, clear);
            a.bind(done);
            // Those of the second chip are over its background.
            a.mov(L, Imm(0x80), D(4));
        }
        a.pop_all(0x001C);
        a.rts();
    }
}

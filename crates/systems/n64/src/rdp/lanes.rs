//! Eight numbers of 32 bits at a time, for [`super::batch`].

/// Eight lanes of 32 bits. Operations whose names end in `16` treat each lane
/// as two numbers of 16 bits, its low and its high half.
///
/// Arithmetic wraps around. Comparisons return a mask: lanes (or halves) with
/// all bits set where they hold, and with none where they do not.
///
/// Implementations differ in speed only.
pub(super) trait Lanes: Copy {
    fn new(lanes: [i32; 8]) -> Self;
    fn array(self) -> [i32; 8];
    fn splat(v: i32) -> Self;

    fn add(self, o: Self) -> Self;
    fn sub(self, o: Self) -> Self;
    fn mul(self, o: Self) -> Self;
    fn and(self, o: Self) -> Self;
    fn or(self, o: Self) -> Self;
    fn xor(self, o: Self) -> Self;
    /// The bits of `self` that `o` does not have.
    fn without(self, o: Self) -> Self;
    fn min(self, o: Self) -> Self;
    fn max(self, o: Self) -> Self;
    fn eq(self, o: Self) -> Self;
    fn gt(self, o: Self) -> Self;
    fn shl<const N: i32>(self) -> Self;
    /// Shift right and fill with zeros.
    fn srl<const N: i32>(self) -> Self;
    /// Shift right and fill with the sign.
    fn sra<const N: i32>(self) -> Self;
    /// Shift every lane by its own number of bits. With numbers outside
    /// 0..32 only the filling is left.
    fn shl_by(self, bits: Self) -> Self;
    fn srl_by(self, bits: Self) -> Self;
    fn sra_by(self, bits: Self) -> Self;

    /// Products of the low halves plus products of the high halves.
    fn mul_add16(self, o: Self) -> Self;
    fn add16(self, o: Self) -> Self;
    fn sub16(self, o: Self) -> Self;
    fn mul16(self, o: Self) -> Self;
    /// `(a * b + 0x4000) >> 15`.
    fn mul_round16(self, o: Self) -> Self;
    fn min16(self, o: Self) -> Self;
    fn max16(self, o: Self) -> Self;
    fn gt16(self, o: Self) -> Self;
    fn shl16<const N: i32>(self) -> Self;
    fn srl16<const N: i32>(self) -> Self;
    fn sra16<const N: i32>(self) -> Self;
    /// The low halves of `self` with the high halves of `high`.
    fn with_high16(self, high: Self) -> Self;

    /// `a` where the mask `self` is set, `b` elsewhere.
    fn select(self, a: Self, b: Self) -> Self;
    /// The highest bit of every lane, that of lane 0 first.
    fn signs(self) -> u32;
    /// Position of the highest set bit, for numbers below 1 << 24; -127 for 0.
    fn highest_bit(self) -> Self;

    /// Entries of a table of eight.
    fn choose(table: &[i32; 8], index: Self) -> Self;
    /// Entries of a table of 64.
    fn lookup(table: &[i32; 64], index: Self) -> Self;
    /// Pairs of 16-bit words, the first one in the low half; `index` counts
    /// pairs.
    fn word_pairs(table: &[u16; 2048], index: Self) -> Self;
    fn bytes(table: &[u8; 0x8000], index: Self) -> Self;

    /// Eight numbers of one byte, without sign.
    fn load8(from: &[u8; 8]) -> Self;
    /// Eight big-endian numbers of two bytes, without sign.
    fn load16(from: &[u8; 16]) -> Self;
    /// Eight big-endian numbers of four bytes.
    fn load32(from: &[u8; 32]) -> Self;
    /// The other way: this writes the low bits.
    fn store8(self, to: &mut [u8; 8]);
    fn store16(self, to: &mut [u8; 16]);
    fn store32(self, to: &mut [u8; 32]);

    #[inline(always)]
    fn zero() -> Self {
        Self::splat(0)
    }

    #[inline(always)]
    fn not(self) -> Self {
        self.xor(Self::splat(-1))
    }

    #[inline(always)]
    fn clamp(self, low: i32, high: i32) -> Self {
        self.max(Self::splat(low)).min(Self::splat(high))
    }

    /// A mask for all lanes.
    #[inline(always)]
    fn all_if(condition: bool) -> Self {
        Self::splat(-i32::from(condition))
    }

    /// The low half of each lane in both of its halves.
    #[inline(always)]
    fn both_low16(self) -> Self {
        self.with_high16(self.shl::<16>())
    }

    /// The high half of each lane in both of its halves.
    #[inline(always)]
    fn both_high16(self) -> Self {
        self.srl::<16>().with_high16(self)
    }
}

/// Lanes for every processor.
#[derive(Clone, Copy)]
#[repr(align(32))]
pub(super) struct Portable([i32; 8]);

impl Portable {
    #[inline(always)]
    fn map(self, f: impl Fn(i32) -> i32) -> Self {
        Self(std::array::from_fn(|n| f(self.0[n])))
    }

    #[inline(always)]
    fn zip(self, o: Self, f: impl Fn(i32, i32) -> i32) -> Self {
        Self(std::array::from_fn(|n| f(self.0[n], o.0[n])))
    }

    #[inline(always)]
    fn zip16(self, o: Self, f: impl Fn(i16, i16) -> i16) -> Self {
        self.zip(o, |a, b| {
            let low = f(a as i16, b as i16);
            let high = f((a >> 16) as i16, (b >> 16) as i16);
            i32::from(low as u16) | i32::from(high) << 16
        })
    }
}

impl Lanes for Portable {
    #[inline(always)]
    fn new(lanes: [i32; 8]) -> Self {
        Self(lanes)
    }
    #[inline(always)]
    fn array(self) -> [i32; 8] {
        self.0
    }
    #[inline(always)]
    fn splat(v: i32) -> Self {
        Self([v; 8])
    }
    #[inline(always)]
    fn add(self, o: Self) -> Self {
        self.zip(o, i32::wrapping_add)
    }
    #[inline(always)]
    fn sub(self, o: Self) -> Self {
        self.zip(o, i32::wrapping_sub)
    }
    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        self.zip(o, i32::wrapping_mul)
    }
    #[inline(always)]
    fn and(self, o: Self) -> Self {
        self.zip(o, |a, b| a & b)
    }
    #[inline(always)]
    fn or(self, o: Self) -> Self {
        self.zip(o, |a, b| a | b)
    }
    #[inline(always)]
    fn xor(self, o: Self) -> Self {
        self.zip(o, |a, b| a ^ b)
    }
    #[inline(always)]
    fn without(self, o: Self) -> Self {
        self.zip(o, |a, b| a & !b)
    }
    #[inline(always)]
    fn min(self, o: Self) -> Self {
        self.zip(o, i32::min)
    }
    #[inline(always)]
    fn max(self, o: Self) -> Self {
        self.zip(o, i32::max)
    }
    #[inline(always)]
    fn eq(self, o: Self) -> Self {
        self.zip(o, |a, b| -i32::from(a == b))
    }
    #[inline(always)]
    fn gt(self, o: Self) -> Self {
        self.zip(o, |a, b| -i32::from(a > b))
    }
    #[inline(always)]
    fn shl<const N: i32>(self) -> Self {
        self.map(|v| v << N)
    }
    #[inline(always)]
    fn srl<const N: i32>(self) -> Self {
        self.map(|v| (v as u32 >> N) as i32)
    }
    #[inline(always)]
    fn sra<const N: i32>(self) -> Self {
        self.map(|v| v >> N)
    }
    #[inline(always)]
    fn shl_by(self, bits: Self) -> Self {
        self.zip(bits, |v, n| v.checked_shl(n as u32).unwrap_or(0))
    }
    #[inline(always)]
    fn srl_by(self, bits: Self) -> Self {
        self.zip(bits, |v, n| {
            (v as u32).checked_shr(n as u32).unwrap_or(0) as i32
        })
    }
    #[inline(always)]
    fn sra_by(self, bits: Self) -> Self {
        self.zip(bits, |v, n| v >> (n as u32).min(31))
    }
    #[inline(always)]
    fn mul_add16(self, o: Self) -> Self {
        self.zip(o, |a, b| {
            let low = i32::from(a as i16) * i32::from(b as i16);
            low.wrapping_add((a >> 16) * (b >> 16))
        })
    }
    #[inline(always)]
    fn add16(self, o: Self) -> Self {
        self.zip16(o, i16::wrapping_add)
    }
    #[inline(always)]
    fn sub16(self, o: Self) -> Self {
        self.zip16(o, i16::wrapping_sub)
    }
    #[inline(always)]
    fn mul16(self, o: Self) -> Self {
        self.zip16(o, i16::wrapping_mul)
    }
    #[inline(always)]
    fn mul_round16(self, o: Self) -> Self {
        self.zip16(o, |a, b| {
            ((i32::from(a) * i32::from(b) + 0x4000) >> 15) as i16
        })
    }
    #[inline(always)]
    fn min16(self, o: Self) -> Self {
        self.zip16(o, i16::min)
    }
    #[inline(always)]
    fn max16(self, o: Self) -> Self {
        self.zip16(o, i16::max)
    }
    #[inline(always)]
    fn gt16(self, o: Self) -> Self {
        self.zip16(o, |a, b| -i16::from(a > b))
    }
    #[inline(always)]
    fn shl16<const N: i32>(self) -> Self {
        self.zip16(self, |v, _| v << N)
    }
    #[inline(always)]
    fn srl16<const N: i32>(self) -> Self {
        self.zip16(self, |v, _| (v as u16 >> N) as i16)
    }
    #[inline(always)]
    fn sra16<const N: i32>(self) -> Self {
        self.zip16(self, |v, _| v >> N)
    }
    #[inline(always)]
    fn with_high16(self, high: Self) -> Self {
        self.zip(high, |l, h| l & 0xFFFF | h & !0xFFFF)
    }
    #[inline(always)]
    fn select(self, a: Self, b: Self) -> Self {
        Self(std::array::from_fn(|n| {
            a.0[n] & self.0[n] | b.0[n] & !self.0[n]
        }))
    }
    #[inline(always)]
    fn signs(self) -> u32 {
        let bits = (0..8).map(|n| (self.0[n] as u32 >> 31) << n);
        bits.sum()
    }
    #[inline(always)]
    fn highest_bit(self) -> Self {
        self.map(|v| {
            if v == 0 {
                -127
            } else {
                31 - v.leading_zeros() as i32
            }
        })
    }
    #[inline(always)]
    fn choose(table: &[i32; 8], index: Self) -> Self {
        index.map(|n| table[n as usize & 7])
    }
    #[inline(always)]
    fn lookup(table: &[i32; 64], index: Self) -> Self {
        index.map(|n| table[n as usize & 63])
    }
    #[inline(always)]
    fn word_pairs(table: &[u16; 2048], index: Self) -> Self {
        index.map(|n| {
            let at = (n as usize & 1023) * 2;
            i32::from(table[at]) | i32::from(table[at + 1]) << 16
        })
    }
    #[inline(always)]
    fn bytes(table: &[u8; 0x8000], index: Self) -> Self {
        index.map(|n| i32::from(table[n as usize & 0x7FFF]))
    }
    #[inline(always)]
    fn load8(from: &[u8; 8]) -> Self {
        Self(from.map(i32::from))
    }
    #[inline(always)]
    fn load16(from: &[u8; 16]) -> Self {
        Self(std::array::from_fn(|n| {
            i32::from(from[2 * n]) << 8 | i32::from(from[2 * n + 1])
        }))
    }
    #[inline(always)]
    fn load32(from: &[u8; 32]) -> Self {
        Self(std::array::from_fn(|n| {
            i32::from_be_bytes([
                from[4 * n],
                from[4 * n + 1],
                from[4 * n + 2],
                from[4 * n + 3],
            ])
        }))
    }
    #[inline(always)]
    fn store8(self, to: &mut [u8; 8]) {
        *to = self.0.map(|v| v as u8);
    }
    #[inline(always)]
    fn store16(self, to: &mut [u8; 16]) {
        for (to, v) in to.as_chunks_mut().0.iter_mut().zip(self.0) {
            *to = (v as u16).to_be_bytes();
        }
    }
    #[inline(always)]
    fn store32(self, to: &mut [u8; 32]) {
        for (to, v) in to.as_chunks_mut().0.iter_mut().zip(self.0) {
            *to = v.to_be_bytes();
        }
    }
}

#[cfg(target_arch = "x86_64")]
pub(super) use avx2::Avx2;

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use super::Lanes;
    use std::arch::x86_64::*;

    /// Lanes in one AVX2 register. Everything here is for code that runs
    /// (inlined) in a function with `#[target_feature(enable = "avx2")]`,
    /// which only a processor with AVX2 may enter.
    #[derive(Clone, Copy)]
    pub(in crate::rdp) struct Avx2(__m256i);

    macro_rules! two {
        ($($name:ident = $intrinsic:ident;)*) => {
            $(
                #[inline(always)]
                fn $name(self, o: Self) -> Self {
                    // SAFETY: see [`Avx2`].
                    Self(unsafe { $intrinsic(self.0, o.0) })
                }
            )*
        };
    }

    macro_rules! shift {
        ($($name:ident = $intrinsic:ident;)*) => {
            $(
                #[inline(always)]
                fn $name<const N: i32>(self) -> Self {
                    // SAFETY: see [`Avx2`].
                    Self(unsafe { $intrinsic::<N>(self.0) })
                }
            )*
        };
    }

    /// The numbers at `start + 4 * index` for every lane. Processors with a
    /// fix for the "Downfall" bug need much longer for the gather instruction
    /// than for eight single loads.
    ///
    /// # Safety
    /// See [`Avx2`], and all of them must be inside one table.
    #[inline(always)]
    unsafe fn gather(start: *const u8, index: Avx2) -> Avx2 {
        let low = gather4(start, _mm256_castsi256_si128(index.0));
        let high = gather4(start, _mm256_extracti128_si256::<1>(index.0));
        Avx2(_mm256_inserti128_si256::<1>(
            _mm256_castsi128_si256(low),
            high,
        ))
    }

    /// # Safety
    /// As for [`gather`].
    #[inline(always)]
    unsafe fn gather4(start: *const u8, index: __m128i) -> __m128i {
        let low = gather2(start, _mm_cvtsi128_si64(index) as u64);
        let high = gather2(start, _mm_extract_epi64::<1>(index) as u64);
        _mm_unpacklo_epi64(low, high)
    }

    /// # Safety
    /// As for [`gather`].
    #[inline(always)]
    unsafe fn gather2(start: *const u8, pair: u64) -> __m128i {
        let [first, second] = [pair as u32, (pair >> 32) as u32]
            .map(|n| start.add(4 * n as usize).cast::<i32>().read_unaligned());
        _mm_insert_epi32::<1>(_mm_cvtsi32_si128(first), second)
    }

    /// Reverse the bytes of every lane.
    ///
    /// # Safety
    /// See [`Avx2`].
    #[inline(always)]
    unsafe fn swap32(v: __m256i) -> __m256i {
        let swap = _mm_setr_epi8(3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12);
        _mm256_shuffle_epi8(v, _mm256_broadcastsi128_si256(swap))
    }

    impl Lanes for Avx2 {
        two! {
            add = _mm256_add_epi32;
            sub = _mm256_sub_epi32;
            mul = _mm256_mullo_epi32;
            and = _mm256_and_si256;
            or = _mm256_or_si256;
            xor = _mm256_xor_si256;
            min = _mm256_min_epi32;
            max = _mm256_max_epi32;
            eq = _mm256_cmpeq_epi32;
            gt = _mm256_cmpgt_epi32;
            shl_by = _mm256_sllv_epi32;
            srl_by = _mm256_srlv_epi32;
            sra_by = _mm256_srav_epi32;
            mul_add16 = _mm256_madd_epi16;
            add16 = _mm256_add_epi16;
            sub16 = _mm256_sub_epi16;
            mul16 = _mm256_mullo_epi16;
            mul_round16 = _mm256_mulhrs_epi16;
            min16 = _mm256_min_epi16;
            max16 = _mm256_max_epi16;
            gt16 = _mm256_cmpgt_epi16;
        }
        shift! {
            shl = _mm256_slli_epi32;
            srl = _mm256_srli_epi32;
            sra = _mm256_srai_epi32;
            shl16 = _mm256_slli_epi16;
            srl16 = _mm256_srli_epi16;
            sra16 = _mm256_srai_epi16;
        }

        #[inline(always)]
        fn new(lanes: [i32; 8]) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_loadu_si256(lanes.as_ptr().cast()) })
        }
        #[inline(always)]
        fn array(self) -> [i32; 8] {
            let mut lanes = [0; 8];
            // SAFETY: see [`Avx2`].
            unsafe { _mm256_storeu_si256(lanes.as_mut_ptr().cast(), self.0) };
            lanes
        }
        #[inline(always)]
        fn splat(v: i32) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_set1_epi32(v) })
        }
        #[inline(always)]
        fn without(self, o: Self) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_andnot_si256(o.0, self.0) })
        }
        #[inline(always)]
        fn with_high16(self, high: Self) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_blend_epi16::<0xAA>(self.0, high.0) })
        }
        #[inline(always)]
        fn select(self, a: Self, b: Self) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_blendv_epi8(b.0, a.0, self.0) })
        }
        #[inline(always)]
        fn signs(self) -> u32 {
            // SAFETY: see [`Avx2`].
            unsafe { _mm256_movemask_ps(_mm256_castsi256_ps(self.0)) as u32 }
        }
        #[inline(always)]
        fn highest_bit(self) -> Self {
            // The exponent of the same number as a float, which is exact.
            // SAFETY: see [`Avx2`].
            let float = Self(unsafe { _mm256_castps_si256(_mm256_cvtepi32_ps(self.0)) });
            float.srl::<23>().sub(Self::splat(127))
        }
        #[inline(always)]
        fn choose(table: &[i32; 8], index: Self) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_permutevar8x32_epi32(Self::new(*table).0, index.0) })
        }
        #[inline(always)]
        fn lookup(table: &[i32; 64], index: Self) -> Self {
            // SAFETY: the index is limited to the 64 entries.
            unsafe { gather(table.as_ptr().cast(), index.and(Self::splat(63))) }
        }
        #[inline(always)]
        fn word_pairs(table: &[u16; 2048], index: Self) -> Self {
            // SAFETY: the index is limited to the 1024 pairs.
            unsafe { gather(table.as_ptr().cast(), index.and(Self::splat(1023))) }
        }
        #[inline(always)]
        fn bytes(table: &[u8; 0x8000], index: Self) -> Self {
            let fours = index.srl::<2>().and(Self::splat(0x1FFF));
            // SAFETY: the index is limited to the 0x2000 fours.
            let four = unsafe { gather(table.as_ptr(), fours) };
            let bits = index.and(Self::splat(3)).shl::<3>();
            four.srl_by(bits).and(Self::splat(0xFF))
        }
        #[inline(always)]
        fn load8(from: &[u8; 8]) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { _mm256_cvtepu8_epi32(_mm_loadl_epi64(from.as_ptr().cast())) })
        }
        #[inline(always)]
        fn load16(from: &[u8; 16]) -> Self {
            // SAFETY: see [`Avx2`].
            unsafe {
                let swap = _mm_setr_epi8(1, 0, 3, 2, 5, 4, 7, 6, 9, 8, 11, 10, 13, 12, 15, 14);
                let words = _mm_shuffle_epi8(_mm_loadu_si128(from.as_ptr().cast()), swap);
                Self(_mm256_cvtepu16_epi32(words))
            }
        }
        #[inline(always)]
        fn load32(from: &[u8; 32]) -> Self {
            // SAFETY: see [`Avx2`].
            Self(unsafe { swap32(_mm256_loadu_si256(from.as_ptr().cast())) })
        }
        #[inline(always)]
        fn store8(self, to: &mut [u8; 8]) {
            // SAFETY: see [`Avx2`].
            unsafe {
                let first = _mm256_set1_epi32(0x0C08_0400);
                let bytes = _mm256_shuffle_epi8(self.0, first);
                let low = _mm256_castsi256_si128(bytes);
                let high = _mm256_extracti128_si256::<1>(bytes);
                _mm_storel_epi64(to.as_mut_ptr().cast(), _mm_unpacklo_epi32(low, high));
            }
        }
        #[inline(always)]
        fn store16(self, to: &mut [u8; 16]) {
            // SAFETY: see [`Avx2`].
            unsafe {
                let first = _mm256_set1_epi64x(0x0C0D_0809_0405_0001);
                let words = _mm256_shuffle_epi8(self.0, first);
                let words = _mm256_permute4x64_epi64::<0b1000>(words);
                _mm_storeu_si128(to.as_mut_ptr().cast(), _mm256_castsi256_si128(words));
            }
        }
        #[inline(always)]
        fn store32(self, to: &mut [u8; 32]) {
            // SAFETY: see [`Avx2`].
            unsafe { _mm256_storeu_si256(to.as_mut_ptr().cast(), swap32(self.0)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Rng;

    /// Every operation gives the same in all implementations.
    fn check<V: Lanes>(rng: &mut Rng) {
        let mut number = || match rng.below(6) {
            0 => rng.pick(&[
                0,
                1,
                -1,
                i32::MIN,
                i32::MAX,
                0x8000_7FFFu32 as i32,
                0x7FFF_8000,
            ]),
            1 => rng.below(40) as i32,
            2 => rng.word() as i32 >> 20,
            3 => (rng.word() >> 8) as i32,
            _ => rng.word() as i32,
        };
        let [a, b, c] = [0; 3].map(|_| [0; 8].map(|_| number()));
        let mask = c.map(|v| v >> 31);
        let (p, q, r) = (Portable(a), Portable(b), Portable(mask));
        let (x, y, z) = (V::new(a), V::new(b), V::new(mask));
        macro_rules! same {
            ($($call:ident $(::<$n:literal>)? ($($arg:tt)*);)*) => {
                $({
                    let expected = same!(@ p q r $call $(::<$n>)? ($($arg)*)).array();
                    let got = same!(@ x y z $call $(::<$n>)? ($($arg)*)).array();
                    assert_eq!(got, expected, "{} {a:X?} {b:X?} {mask:X?}", stringify!($call));
                })*
            };
            (@ $a:ident $b:ident $c:ident $call:ident $(::<$n:literal>)? ()) => {
                $a.$call $(::<$n>)? ()
            };
            (@ $a:ident $b:ident $c:ident $call:ident (b)) => { $a.$call($b) };
            (@ $a:ident $b:ident $c:ident $call:ident (mask, b)) => { $c.$call($a, $b) };
        }
        same! {
            add(b); sub(b); mul(b); and(b); or(b); xor(b); without(b); min(b); max(b);
            eq(b); gt(b); shl::<7>(); srl::<7>(); sra::<7>(); shl::<31>(); sra::<31>();
            shl_by(b); srl_by(b); sra_by(b);
            mul_add16(b); add16(b); sub16(b); mul16(b); min16(b); max16(b); gt16(b);
            shl16::<3>(); srl16::<3>(); sra16::<3>(); with_high16(b);
            both_low16(); both_high16(); not(); select(mask, b);
        }
        // Both numbers -32768: no real value comes near.
        if !a
            .iter()
            .zip(&b)
            .any(|(a, b)| [a >> 16, *a as i16 as i32] == [b >> 16, -32768])
        {
            let half = |v: i32| (v as i16).max(-32767) as u16 as i32 | (v >> 16).max(-32767) << 16;
            let (a, b) = (a.map(half), b.map(half));
            let got = V::new(a).mul_round16(V::new(b)).array();
            assert_eq!(got, Portable(a).mul_round16(Portable(b)).array());
        }
        assert_eq!(x.signs(), p.signs());
        let small = a.map(|v| v & 0xFF_FFFF);
        let (got, expected) = (V::new(small).highest_bit(), Portable(small).highest_bit());
        assert_eq!(got.array(), expected.array(), "{small:X?}");
    }

    fn check_memory<V: Lanes>(rng: &mut Rng) {
        let mut bytes = [0u8; 0x8000];
        bytes.fill_with(|| rng.word() as u8);
        let numbers: [i32; 64] = std::array::from_fn(|_| rng.word() as i32);
        let words: [u16; 2048] = std::array::from_fn(|_| rng.word() as u16);
        for _ in 0..200 {
            let index = [0; 8].map(|_| rng.word() as i32);
            let (x, p) = (V::new(index), Portable(index));
            let table = std::array::from_fn(|n| numbers[n]);
            assert_eq!(V::choose(&table, x).array(), Portable::choose(&table, p).0);
            assert_eq!(
                V::lookup(&numbers, x).array(),
                Portable::lookup(&numbers, p).0
            );
            assert_eq!(
                V::word_pairs(&words, x).array(),
                Portable::word_pairs(&words, p).0
            );
            assert_eq!(V::bytes(&bytes, x).array(), Portable::bytes(&bytes, p).0);
            let at = rng.below(0x7FC0) as usize;
            let (eight, more) = (bytes[at..].first_chunk().unwrap(), &bytes[at..]);
            assert_eq!(V::load8(eight).array(), Portable::load8(eight).0);
            let sixteen = more.first_chunk().unwrap();
            assert_eq!(V::load16(sixteen).array(), Portable::load16(sixteen).0);
            let all = more.first_chunk().unwrap();
            assert_eq!(V::load32(all).array(), Portable::load32(all).0);
            let (mut a, mut b) = ([0; 8], [0; 8]);
            x.store8(&mut a);
            p.store8(&mut b);
            assert_eq!(a, b);
            let (mut a, mut b) = ([0; 16], [0; 16]);
            x.store16(&mut a);
            p.store16(&mut b);
            assert_eq!(a, b);
            let (mut a, mut b) = ([0; 32], [0; 32]);
            x.store32(&mut a);
            p.store32(&mut b);
            assert_eq!(a, b);
            V::load32(&a).store32(&mut b);
            assert_eq!(a, b, "what is loaded is stored again");
        }
    }

    #[test]
    fn all_lanes_do_the_same() {
        let mut rng = Rng(1);
        check::<Portable>(&mut rng);
        check_memory::<Portable>(&mut rng);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            for _ in 0..20_000 {
                check::<Avx2>(&mut rng);
            }
            check_memory::<Avx2>(&mut rng);
        }
    }
}

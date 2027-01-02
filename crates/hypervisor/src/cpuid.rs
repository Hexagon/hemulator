//! What CPUID says about the processors: that of the host, as one package with as many cores
//! as the machine has processors.
//!
//! References: Intel SDM volume 2, CPUID, functions 1, 4, Bh and 1Fh; AMD64 APM volume 3,
//! appendix E, functions 8000_0001h, 8000_0008h, 8000_001Dh and 8000_001Eh.

/// Number of bits for the number of a core
fn bits(cores: u32) -> u32 {
    cores.next_power_of_two().trailing_zeros()
}

/// Put `value` in the bits of `register` from `first`.
fn put(register: &mut u32, first: u32, width: u32, value: u32) {
    let mask = ((1u64 << width) - 1) as u32;
    *register = *register & !(mask << first) | (value & mask) << first;
}

/// EAX, EBX, ECX and EDX for processor `id` of `cores`, from what the host answers.
/// Only the functions that are named here change.
pub fn answer(function: u32, index: u32, host: [u32; 4], id: u32, cores: u32) -> [u32; 4] {
    const HYPERVISOR: u32 = 1 << 31;
    const SEVERAL: u32 = 28;
    let room = 1 << bits(cores);
    let several = (cores > 1) as u32;
    let [mut eax, mut ebx, mut ecx, mut edx] = host;
    match function {
        // 1Fh says the same as Bh, which older systems know too.
        0 => eax = eax.min(0x1E),
        1 => {
            put(&mut ebx, 16, 8, room);
            put(&mut ebx, 24, 8, id);
            ecx |= HYPERVISOR;
            put(&mut edx, SEVERAL, 1, several);
        }
        // The caches. All cores share the third one.
        4 | 0x8000_001D if eax & 0x1F != 0 => {
            let is_shared = eax >> 5 & 7 >= 3;
            put(&mut eax, 14, 12, if is_shared { room - 1 } else { 0 });
            if function == 4 {
                put(&mut eax, 26, 6, room - 1);
            }
        }
        // A core has one thread, and the package has the cores.
        0xB => {
            (eax, ebx, ecx) = match index {
                0 => (0, 1, 1 << 8),
                1 => (bits(cores), cores, 2 << 8),
                _ => (0, 0, 0),
            };
            (ecx, edx) = (ecx | index & 0xFF, id);
        }
        0x1F => return [0; 4],
        // AMD: each processor that CPUID counts is a core
        0x8000_0001 => put(&mut ecx, 1, 1, several),
        0x8000_0008 => {
            put(&mut ecx, 0, 8, cores - 1);
            put(&mut ecx, 12, 4, bits(cores));
        }
        0x8000_001E => {
            eax = id;
            put(&mut ebx, 0, 16, id);
            put(&mut ecx, 0, 11, 0);
        }
        _ => {}
    }
    [eax, ebx, ecx, edx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_package_with_three_cores() {
        let second = |function, host| answer(function, 0, host, 2, 3);
        assert_eq!(second(0, [0x20, 1, 2, 3]), [0x1E, 1, 2, 3]);
        let features = [0x506E3, 0x0710_0800, 0x0020_0000, 0xFF];
        let expected = [0x506E3, 0x0204_0800, 0x8020_0000, 0x1000_00FF];
        assert_eq!(second(1, features), expected);
        // A cache of the second level that two threads share, in a package of eight cores
        let cache = [0x1C00_4143, 0x1C0_003F, 0x3FF, 0];
        assert_eq!(second(4, cache), [0x0C00_0143, 0x1C0_003F, 0x3FF, 0]);
        assert_eq!(second(4, [0; 4]), [0; 4], "the end of the list");
        let sizes = [0x3027, 0, 0x700F, 0];
        assert_eq!(second(0x8000_0008, sizes), [0x3027, 0, 0x2002, 0]);
        assert_eq!(second(7, [1, 2, 3, 4]), [1, 2, 3, 4], "as in the host");

        let layout = |index| answer(0xB, index, [9; 4], 2, 3);
        assert_eq!(layout(0), [0, 1, 0x100, 2]);
        assert_eq!(layout(1), [2, 3, 0x201, 2]);
        assert_eq!(layout(2), [0, 0, 2, 2]);

        let alone = [0x506E3, 0x0001_0800, 0x8020_0000, 0xFF];
        assert_eq!(answer(1, 0, features, 0, 1), alone);
        assert_eq!(answer(0xB, 1, [9; 4], 0, 1), [0, 1, 0x201, 0]);
    }
}

//! What CPUID says about the processors: that of the host, as one package with as many cores
//! as the machine has processors.
//!
//! References: Intel SDM volume 2, CPUID, functions 1, 4, Bh and 1Fh; AMD64 APM volume 3,
//! appendix E, functions 8000_0001h, 8000_0008h, 8000_001Dh and 8000_001Eh.

use kvm_bindings::{kvm_cpuid_entry2, KVM_CPUID_FLAG_SIGNIFCANT_INDEX};

/// Number of bits for the number of a core
fn bits(cores: u32) -> u32 {
    cores.next_power_of_two().trailing_zeros()
}

/// Put `value` in the bits of `register` from `first`.
fn put(register: &mut u32, first: u32, width: u32, value: u32) {
    let mask = ((1u64 << width) - 1) as u32;
    *register = *register & !(mask << first) | (value & mask) << first;
}

/// The answers for processor `id` of `cores`, from those that the host can give
pub fn answers(
    host: &[kvm_cpuid_entry2],
    id: u32,
    cores: u32,
    deadline: bool,
) -> Vec<kvm_cpuid_entry2> {
    const HYPERVISOR: u32 = 1 << 31;
    const DEADLINE: u32 = 1 << 24;
    const SEVERAL: u32 = 1 << 28;
    let room = 1 << bits(cores);
    // Both functions for the layout are the same here, and older systems only know one.
    let is_layout = |function| matches!(function, 0xB | 0x1F);
    let mut all: Vec<_> = host
        .iter()
        .copied()
        .filter(|entry| !is_layout(entry.function))
        .collect();
    for entry in &mut all {
        match entry.function {
            0 => entry.eax = entry.eax.min(0x1E),
            1 => {
                put(&mut entry.ebx, 16, 8, room);
                put(&mut entry.ebx, 24, 8, id);
                entry.ecx |= HYPERVISOR;
                put(
                    &mut entry.ecx,
                    DEADLINE.trailing_zeros(),
                    1,
                    deadline as u32,
                );
                put(
                    &mut entry.edx,
                    SEVERAL.trailing_zeros(),
                    1,
                    (cores > 1) as u32,
                );
            }
            // The caches. All cores share the third one.
            4 | 0x8000_001D if entry.eax & 0x1F != 0 => {
                let is_shared = entry.eax >> 5 & 7 >= 3;
                put(&mut entry.eax, 14, 12, if is_shared { room - 1 } else { 0 });
                if entry.function == 4 {
                    put(&mut entry.eax, 26, 6, room - 1);
                }
            }
            // AMD: each processor that CPUID counts is a core
            0x8000_0001 => put(&mut entry.ecx, 1, 1, (cores > 1) as u32),
            0x8000_0008 => {
                put(&mut entry.ecx, 0, 8, cores - 1);
                put(&mut entry.ecx, 12, 4, bits(cores));
            }
            0x8000_001E => {
                entry.eax = id;
                put(&mut entry.ebx, 0, 16, id);
                put(&mut entry.ecx, 0, 11, 0);
            }
            _ => {}
        }
    }
    if host
        .iter()
        .any(|entry| entry.function == 0 && entry.eax >= 0xB)
    {
        // A core has one thread, and the package has the cores.
        for (index, shift, count, kind) in [(0, 0, 1, 1), (1, bits(cores), cores, 2), (2, 0, 0, 0)]
        {
            all.push(kvm_cpuid_entry2 {
                function: 0xB,
                index,
                flags: KVM_CPUID_FLAG_SIGNIFCANT_INDEX,
                eax: shift,
                ebx: count,
                ecx: kind << 8 | index,
                edx: id,
                ..Default::default()
            });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(function: u32, [eax, ebx, ecx, edx]: [u32; 4]) -> kvm_cpuid_entry2 {
        kvm_cpuid_entry2 {
            function,
            eax,
            ebx,
            ecx,
            edx,
            ..Default::default()
        }
    }

    fn find(all: &[kvm_cpuid_entry2], function: u32, index: u32) -> [u32; 4] {
        let mut found = all
            .iter()
            .filter(|e| e.function == function && e.index == index);
        let e = found.next().unwrap();
        assert!(found.next().is_none(), "{function:X} is there twice");
        [e.eax, e.ebx, e.ecx, e.edx]
    }

    #[test]
    fn one_package_with_three_cores() {
        let host = [
            entry(0, [0x20, 1, 2, 3]),
            entry(1, [0x506E3, 0x0710_0800, 0x0120_0000, 0xFF]),
            // A cache of the second level, for two threads, and its eight cores
            entry(4, [0x1C00_4143, 0x1C0_003F, 0x3FF, 0]),
            entry(0xB, [1, 2, 0x100, 7]),
            entry(0x1F, [1, 2, 0x100, 7]),
            entry(0x8000_0008, [0x3027, 0, 0x700F, 0]),
        ];
        let all = answers(&host, 2, 3, true);
        assert_eq!(find(&all, 0, 0), [0x1E, 1, 2, 3]);
        assert_eq!(
            find(&all, 1, 0),
            [0x506E3, 0x0204_0800, 0x8120_0000, 0x1000_00FF]
        );
        assert_eq!(find(&all, 4, 0), [0x0C00_0143, 0x1C0_003F, 0x3FF, 0]);
        assert_eq!(find(&all, 0xB, 0), [0, 1, 0x100, 2]);
        assert_eq!(find(&all, 0xB, 1), [2, 3, 0x201, 2]);
        assert_eq!(find(&all, 0xB, 2), [0, 0, 2, 2]);
        assert!(all.iter().all(|e| e.function != 0x1F));
        assert_eq!(find(&all, 0x8000_0008, 0), [0x3027, 0, 0x2002, 0]);

        let alone = answers(&host, 0, 1, false);
        assert_eq!(
            find(&alone, 1, 0),
            [0x506E3, 0x0001_0800, 0x8020_0000, 0xFF]
        );
        assert_eq!(find(&alone, 0xB, 1), [0, 1, 0x201, 0]);
    }
}

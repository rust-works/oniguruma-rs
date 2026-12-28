//! Looking for a byte of a set at many places at once: NEON on aarch64, AVX2 or SSSE3 on x86_64
//! where the processor has them, and a byte at a time elsewhere.
//!
//! # Safety
//!
//! The only unsafe operations are loads of whole blocks, each from a slice of exactly that length,
//! and calls of functions for processor features that are known to be there.

use crate::types::{bitset_at, BitSet};

/// The offset of the first byte of `hay` that is in `set`.
#[inline(never)]
pub(crate) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find(set, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX2 && hay.len() >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::find(set, hay) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::find(set, hay) };
        }
    }
    find_bytewise(set, hay)
}

fn find_bytewise(set: &BitSet, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&c| bitset_at(set, u32::from(c)))
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon",
    not(miri)
))]
#[allow(unsafe_code)]
mod neon {
    use super::BitSet;
    use core::arch::aarch64::*;

    pub(super) const BLOCK: usize = 16;

    #[inline]
    #[target_feature(enable = "neon")]
    fn load(b: &[u8; BLOCK]) -> uint8x16_t {
        // SAFETY: `b` is 16 readable bytes.
        unsafe { vld1q_u8(b.as_ptr()) }
    }

    /// `hay` is not shorter than a block.
    #[target_feature(enable = "neon")]
    pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
        // the set as 32 bytes: byte `c >> 3` has the bit `c & 7`
        let table = uint8x16x2_t(
            vreinterpretq_u8_u32(load_words(&[set[0], set[1], set[2], set[3]])),
            vreinterpretq_u8_u32(load_words(&[set[4], set[5], set[6], set[7]])),
        );
        let bits = load(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
        let low = vdupq_n_u8(7);
        // four bits for each byte of the block, set where it is in the set
        let members = |b: &[u8; BLOCK]| {
            let v = load(b);
            let row = vqtbl2q_u8(table, vshrq_n_u8::<3>(v));
            let m = vtstq_u8(row, vqtbl1q_u8(bits, vandq_u8(v, low)));
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                m,
            ))))
        };

        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = members(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize / 4);
            }
        }
        // the last block again with the rest: what was looked at has no member
        let m = members(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize / 4)
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn load_words(w: &[u32; 4]) -> uint32x4_t {
        // SAFETY: `w` is 4 readable words.
        unsafe { vld1q_u32(w.as_ptr()) }
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod x86 {
    use core::arch::x86_64::*;
    use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

    /// What `level` returns: each has those below it.
    const NEITHER: u8 = 1;
    pub(super) const SSSE3: u8 = 2;
    pub(super) const AVX2: u8 = 3;

    /// Which of the above can be used. Remembered, as asking is slow, most of all in a virtual
    /// machine; every thread that asks finds the same.
    #[inline]
    pub(super) fn level() -> u8 {
        static KNOWN: AtomicU8 = AtomicU8::new(0);
        match KNOWN.load(Relaxed) {
            0 => {
                let level = detect();
                KNOWN.store(level, Relaxed);
                level
            }
            level => level,
        }
    }

    // `__cpuid` is a safe function in newer versions of Rust.
    #[allow(unused_unsafe)]
    #[cold]
    fn detect() -> u8 {
        const HAS_SSSE3: u32 = 1 << 9;
        const OSXSAVE_AND_AVX: u32 = 1 << 27 | 1 << 28;
        const XMM_AND_YMM: u64 = 0b110;

        // SAFETY: every x86_64 processor has CPUID, and leaf 7 is asked for only if it is there.
        // OSXSAVE says that XGETBV can be used.
        unsafe {
            let features = __cpuid(1).ecx;
            if features & HAS_SSSE3 == 0 {
                NEITHER
            } else if __cpuid(0).eax >= 7
                && features & OSXSAVE_AND_AVX == OSXSAVE_AND_AVX
                && xcr0() & XMM_AND_YMM == XMM_AND_YMM
                && __cpuid_count(7, 0).ebx & 1 << 5 != 0
            {
                AVX2
            } else {
                SSSE3
            }
        }
    }

    #[allow(unused_unsafe)]
    #[target_feature(enable = "xsave")]
    fn xcr0() -> u64 {
        // SAFETY: register 0 is there wherever XGETBV is.
        unsafe { _xgetbv(0) }
    }
}

/// For what is too short for AVX2, and for processors without it.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod ssse3 {
    use super::BitSet;
    use core::arch::x86_64::*;

    pub(super) const BLOCK: usize = 16;

    #[inline]
    #[target_feature(enable = "ssse3")]
    fn load(b: &[u8; BLOCK]) -> __m128i {
        // SAFETY: `b` is 16 readable bytes, and the load needs no alignment.
        unsafe { _mm_loadu_si128(b.as_ptr().cast()) }
    }

    /// `hay` is not shorter than a block.
    #[target_feature(enable = "ssse3")]
    pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
        // The set as in `avx2::find`. There is no blend before SSE4.1, but a shuffle gives 0 where
        // the top bit of the index is set: each half is looked up with that bit set for the bytes
        // of the other one.
        let w = set.map(|w| w as i32);
        let ascii = _mm_setr_epi32(w[0], w[1], w[2], w[3]);
        let other = _mm_setr_epi32(w[4], w[5], w[6], w[7]);
        let bits = _mm_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low, top) = (_mm_set1_epi8(15), _mm_set1_epi8(7), _mm_set1_epi8(-128));
        // a bit for each byte of the block, set where it is in the set
        let members = |b: &[u8; BLOCK]| {
            let v = load(b);
            let row = _mm_and_si128(_mm_srli_epi16::<3>(v), row_mask);
            let row = _mm_or_si128(row, _mm_and_si128(v, top));
            let row = _mm_or_si128(
                _mm_shuffle_epi8(ascii, row),
                _mm_shuffle_epi8(other, _mm_xor_si128(row, top)),
            );
            let bit = _mm_shuffle_epi8(bits, _mm_and_si128(v, low));
            _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_and_si128(row, bit), bit)) as u32
        };

        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = members(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize);
            }
        }
        // the last block again with the rest: what was looked at has no member
        let m = members(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize)
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod avx2 {
    use super::BitSet;
    use core::arch::x86_64::*;

    pub(super) const BLOCK: usize = 32;

    #[inline]
    #[target_feature(enable = "avx2")]
    fn load(b: &[u8; BLOCK]) -> __m256i {
        // SAFETY: `b` is 32 readable bytes, and the load needs no alignment.
        unsafe { _mm256_loadu_si256(b.as_ptr().cast()) }
    }

    /// `hay` is not shorter than a block.
    #[target_feature(enable = "avx2")]
    pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
        // The set as bytes: byte `c >> 3` has the bit `c & 7`. A shuffle looks up 16 of them, so
        // there is one for the bytes below 0x80 and one for the others.
        let w = set.map(|w| w as i32);
        let ascii = _mm256_broadcastsi128_si256(_mm_setr_epi32(w[0], w[1], w[2], w[3]));
        let other = _mm256_broadcastsi128_si256(_mm_setr_epi32(w[4], w[5], w[6], w[7]));
        let bits = _mm256_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low) = (_mm256_set1_epi8(15), _mm256_set1_epi8(7));
        // a bit for each byte of the block, set where it is in the set
        let members = |b: &[u8; BLOCK]| {
            let v = load(b);
            let row = _mm256_and_si256(_mm256_srli_epi16::<3>(v), row_mask);
            let row = _mm256_blendv_epi8(
                _mm256_shuffle_epi8(ascii, row),
                _mm256_shuffle_epi8(other, row),
                v,
            );
            let bit = _mm256_shuffle_epi8(bits, _mm256_and_si256(v, low));
            _mm256_movemask_epi8(_mm256_cmpeq_epi8(_mm256_and_si256(row, bit), bit)) as u32
        };

        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = members(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize);
            }
        }
        // the last block again with the rest: what was looked at has no member
        let m = members(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::bitset_set_bit;
    use alloc::vec::Vec;

    #[test]
    fn every_byte_is_looked_up() {
        for c in 0..=255u8 {
            let mut set = BitSet::default();
            bitset_set_bit(&mut set, u32::from(c));
            for d in 0..=255u8 {
                let want = (c == d).then_some(0);
                assert_eq!(find(&set, &[d; 70]), want, "{c:#x} {d:#x}");
                assert_eq!(find(&set, &[d; 20]), want, "{c:#x} {d:#x}");
            }
        }
    }

    #[test]
    fn finds_the_first_place() {
        let lens = if cfg!(miri) { 40 } else { 140 };
        let mut buf = Vec::new();
        for len in 0..lens {
            for start in 0..if cfg!(miri) { 1 } else { 33 } {
                for at in 0..=len {
                    // not at `at` alone, and in the bytes around the slice as well
                    buf.clear();
                    buf.resize(start + len + 40, b'.');
                    buf[..start].fill(0xc3);
                    buf[start + at..].fill(0xc3);
                    let mut set = BitSet::default();
                    bitset_set_bit(&mut set, 0xc3);
                    let want = (at < len).then_some(at);
                    let hay = &buf[start..start + len];
                    assert_eq!(find(&set, hay), want, "{len} {start} {at}");
                    assert_eq!(find_bytewise(&set, hay), want);
                }
            }
        }
    }

    #[test]
    fn agrees_with_a_byte_at_a_time() {
        let mut x = 7u32;
        let mut next = || {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            x >> 16
        };
        for i in 0..if cfg!(miri) { 50 } else { 20_000 } {
            let mut set = BitSet::default();
            for _ in 0..1 + i % 6 {
                bitset_set_bit(&mut set, next() & 0xff);
            }
            let hay: Vec<u8> = (0..next() % 200).map(|_| next() as u8).collect();
            assert_eq!(find(&set, &hay), find_bytewise(&set, &hay));
        }
    }

    /// `find` gives it only what is too short for AVX2 where there is AVX2.
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    #[test]
    fn ssse3_finds_the_first_place_in_long_text_too() {
        if x86::level() < x86::SSSE3 {
            return;
        }
        for c in [0, b'#', 0x7f, 0x80, 0xc3, 0xff] {
            let mut set = BitSet::default();
            bitset_set_bit(&mut set, u32::from(c));
            for len in ssse3::BLOCK..100 {
                for at in 0..=len {
                    let mut hay = alloc::vec![c ^ 0x80; len];
                    hay[at..].fill(c);
                    #[allow(unsafe_code)]
                    // SAFETY: the processor has SSSE3.
                    let found = unsafe { ssse3::find(&set, &hay) };
                    assert_eq!(found, (at < len).then_some(at), "{c:#x} {len} {at}");
                }
            }
        }
    }
}

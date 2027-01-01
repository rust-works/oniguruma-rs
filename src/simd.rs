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

/// The offset of the first byte of `hay` that is in `a` and that a byte in `b` comes after, or
/// that is in `a` and not ASCII. The last byte only counts as one that comes after.
#[inline(never)]
pub(crate) fn find_pair(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() > neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_pair(a, b, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() > ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX2 && hay.len() > avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::find_pair(a, b, hay) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::find_pair(a, b, hay) };
        }
    }
    find_pair_bytewise(a, b, hay)
}

fn find_pair_bytewise(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
    hay.windows(2).position(|w| {
        bitset_at(a, u32::from(w[0])) && (w[0] >= 0x80 || bitset_at(b, u32::from(w[1])))
    })
}

/// `find` for the last such byte.
#[inline(never)]
pub(crate) fn rfind(set: &BitSet, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::rfind(set, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX2 && hay.len() >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::rfind(set, hay) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::rfind(set, hay) };
        }
    }
    rfind_bytewise(set, hay)
}

fn rfind_bytewise(set: &BitSet, hay: &[u8]) -> Option<usize> {
    hay.iter().rposition(|&c| bitset_at(set, u32::from(c)))
}

/// `find_pair` for the last such byte.
#[inline(never)]
pub(crate) fn rfind_pair(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() > neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::rfind_pair(a, b, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() > ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX2 && hay.len() > avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::rfind_pair(a, b, hay) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::rfind_pair(a, b, hay) };
        }
    }
    rfind_pair_bytewise(a, b, hay)
}

fn rfind_pair_bytewise(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
    hay.windows(2).rposition(|w| {
        bitset_at(a, u32::from(w[0])) && (w[0] >= 0x80 || bitset_at(b, u32::from(w[1])))
    })
}

/// The offset of the first `c` in `hay`.
#[inline(never)]
pub(crate) fn find_byte(c: u8, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_byte(c, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::find_byte(c, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::find_byte(c, hay) };
    }
    hay.iter().position(|&d| d == c)
}

/// The offset of the last `c` in `hay`.
#[inline(never)]
pub(crate) fn rfind_byte(c: u8, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::rfind_byte(c, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::rfind_byte(c, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::rfind_byte(c, hay) };
    }
    hay.iter().rposition(|&d| d == c)
}

/// How many times `c` occurs in `hay`, and the offset of the last one.
#[inline(never)]
pub(crate) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::count_and_last_byte(c, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::count_and_last_byte(c, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::count_and_last_byte(c, hay) };
    }
    count_and_last_byte_bytewise(c, hay)
}

fn count_and_last_byte_bytewise(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
    let mut n = 0;
    let mut last = None;
    for (i, &b) in hay.iter().enumerate() {
        if b == c {
            n += 1;
            last = Some(i);
        }
    }
    (n, last)
}

/// Scans a prefix of `hay` that is structurally clean UTF-8 (ASCII `< 0x80` and valid 2/3/4-byte
/// sequences `[0xc0..=0xf4, 0x80..=0xbf, ...]`) containing no byte `== stop` (when `Some`).
/// Returns `(bytes_consumed, char_count)` ending on a character boundary; the caller finishes the
/// remainder scalar.
#[inline(never)]
pub(crate) fn scan_utf8_any(hay: &[u8], stop: Option<u8>) -> (usize, usize) {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::scan_utf8_any(hay, stop) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::scan_utf8_any(hay, stop) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::scan_utf8_any(hay, stop) };
    }
    let _ = (hay, stop);
    (0, 0)
}

/// Scans a prefix of `hay` that is structurally clean UTF-8 (and contains no `\n` when `!ml`),
/// simultaneously counting occurrences of `c` and finding the last one. `c` must not be a UTF-8
/// continuation byte (`c & 0xc0 != 0x80`), so every match in clean UTF-8 is a character start.
/// Returns `(bytes_consumed, count, last)` strictly for `hay[..bytes_consumed]`.
#[inline(never)]
pub(crate) fn scan_utf8_peek(hay: &[u8], c: u8, ml: bool) -> (usize, usize, Option<usize>) {
    debug_assert!(c & 0xc0 != 0x80);
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::scan_utf8_peek(hay, c, ml) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::scan_utf8_peek(hay, c, ml) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::scan_utf8_peek(hay, c, ml) };
    }
    let _ = (hay, c, ml);
    (0, 0, None)
}

/// Backs `off` (0 or a validated block boundary `>= 16`) up to the start of any incomplete
/// multi-byte UTF-8 character straddling `off`.
#[cfg(any(
    all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ),
    all(target_arch = "x86_64", target_feature = "sse2", not(miri))
))]
#[inline]
fn utf8_rollback(hay: &[u8], off: usize) -> usize {
    if off == 0 {
        0
    } else if hay[off - 1] >= 0xc0 {
        off - 1
    } else if hay[off - 2] >= 0xe0 {
        off - 2
    } else if hay[off - 3] >= 0xf0 {
        off - 3
    } else {
        off
    }
}

/// The first place of `target` in `hay`, which has room for it at 9 places or more. `pair` is
/// the offsets of two bytes of `target`, in order, that are looked for first.
#[inline(never)]
pub(crate) fn find_exact(target: &[u8], pair: (u8, u8), hay: &[u8]) -> Option<usize> {
    let (i, j) = (usize::from(pair.0), usize::from(pair.1));
    let places = (hay.len() + 1).checked_sub(target.len())?;
    let (a, b) = (target[i], target[j]);
    let (at_a, at_b) = (&hay[i..i + places], &hay[j..j + places]);
    let is_at = |p: usize| starts_with(&hay[p..], target);

    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if places >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_two(a, b, at_a, at_b, is_at) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if places >= sse2::BLOCK {
        if places >= 4 * avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::find_two(a, b, at_a, at_b, is_at) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::find_two(a, b, at_a, at_b, is_at) };
    }
    find_two_by_words(a, b, at_a, at_b, is_at)
}

/// The last place of `target` in `hay`. `pair` is the offsets of two bytes of `target`, in order,
/// that are looked for first.
#[inline(never)]
pub(crate) fn rfind_exact(target: &[u8], pair: (u8, u8), hay: &[u8]) -> Option<usize> {
    let (i, j) = (usize::from(pair.0), usize::from(pair.1));
    let places = (hay.len() + 1).checked_sub(target.len())?;
    let (a, b) = (target[i], target[j]);
    let (at_a, at_b) = (&hay[i..i + places], &hay[j..j + places]);
    let is_at = |p: usize| starts_with(&hay[p..], target);

    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if places >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::rfind_two(a, b, at_a, at_b, is_at) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if places >= sse2::BLOCK {
        if places >= 4 * avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::rfind_two(a, b, at_a, at_b, is_at) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::rfind_two(a, b, at_a, at_b, is_at) };
    }
    rfind_two_by_words(a, b, at_a, at_b, is_at)
}

/// `hay.starts_with(target)`, without a call for the few bytes that this mostly is.
#[inline(always)]
pub(crate) fn starts_with(hay: &[u8], target: &[u8]) -> bool {
    let n = target.len();
    let Some(hay) = hay.get(..n) else {
        return false;
    };
    match (
        hay.first_chunk::<8>(),
        target.first_chunk::<8>(),
        hay.last_chunk::<8>(),
        target.last_chunk::<8>(),
    ) {
        (Some(a), Some(b), Some(c), Some(d)) => {
            u64::from_ne_bytes(*a) == u64::from_ne_bytes(*b)
                && u64::from_ne_bytes(*c) == u64::from_ne_bytes(*d)
                && (n <= 16 || hay == target)
        }
        _ => match (
            hay.first_chunk::<4>(),
            target.first_chunk::<4>(),
            hay.last_chunk::<4>(),
            target.last_chunk::<4>(),
        ) {
            (Some(a), Some(b), Some(c), Some(d)) => {
                (u32::from_ne_bytes(*a) ^ u32::from_ne_bytes(*b))
                    | (u32::from_ne_bytes(*c) ^ u32::from_ne_bytes(*d))
                    == 0
            }
            // 0 to 3: the first, the middle and the last one are all of them
            _ => {
                n == 0
                    || (hay[0] ^ target[0])
                        | (hay[n / 2] ^ target[n / 2])
                        | (hay[n - 1] ^ target[n - 1])
                        == 0
            }
        },
    }
}

/// The first `p` with `a` at `p` of `at_a` and `b` at `p` of `at_b` for which `is_at`. The two are
/// of the same length, which is 8 or more.
#[inline(always)]
fn find_two_by_words(
    a: u8,
    b: u8,
    at_a: &[u8],
    at_b: &[u8],
    is_at: impl Fn(usize) -> bool,
) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    let (a, b) = (LO * u64::from(a), LO * u64::from(b));
    // The lowest bit set is that of the first place that has both, and those above it can be
    // wrong.
    let marks = |x: &[u8; 8], y: &[u8; 8]| {
        let x = (u64::from_le_bytes(*x) ^ a) | (u64::from_le_bytes(*y) ^ b);
        x.wrapping_sub(LO) & !x & (LO << 7)
    };
    let mut p = 0;
    for (x, y) in at_a.as_chunks().0.iter().zip(at_b.as_chunks().0) {
        let mut m = marks(x, y);
        while m != 0 {
            let p = p + m.trailing_zeros() as usize / 8;
            if is_at(p) {
                return Some(p);
            }
            m &= m - 1;
        }
        p += 8;
    }
    if p == at_a.len() {
        return None;
    }
    p = at_a.len() - 8;
    let mut m = marks(at_a.last_chunk()?, at_b.last_chunk()?);
    while m != 0 {
        let p = p + m.trailing_zeros() as usize / 8;
        if is_at(p) {
            return Some(p);
        }
        m &= m - 1;
    }
    None
}

/// The last `p` with `a` at `p` of `at_a` and `b` at `p` of `at_b` for which `is_at`. The two are
/// of the same length.
#[inline(always)]
fn rfind_two_by_words(
    a: u8,
    b: u8,
    at_a: &[u8],
    at_b: &[u8],
    is_at: impl Fn(usize) -> bool,
) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = LO << 7;
    if at_a.len() < 8 {
        return (0..at_a.len())
            .rev()
            .find(|&p| at_a[p] == a && at_b[p] == b && is_at(p));
    }
    let (a, b) = (LO * u64::from(a), LO * u64::from(b));
    let marks = |x: &[u8; 8], y: &[u8; 8]| {
        let x = (u64::from_le_bytes(*x) ^ a) | (u64::from_le_bytes(*y) ^ b);
        !(((x & !HI).wrapping_add(!HI)) | x) & HI
    };
    let look = |p: usize, mut m: u64| {
        while m != 0 {
            let bit = m.ilog2() as usize;
            let off = bit / 8;
            if is_at(p + off) {
                return Some(p + off);
            }
            m &= !(1u64 << bit);
        }
        None
    };
    let (rest, blocks_a) = at_a.as_rchunks::<8>();
    let (_, blocks_b) = at_b.as_rchunks::<8>();
    for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate().rev() {
        let m = marks(x, y);
        if m != 0 {
            let found = look(rest.len() + i * 8, m);
            if found.is_some() {
                return found;
            }
        }
    }
    if rest.is_empty() {
        return None;
    }
    let mask = (1u64 << (rest.len() * 8)) - 1;
    look(0, marks(at_a.first_chunk()?, at_b.first_chunk()?) & mask)
}

/// `find` and `find_pair` of the modules below, from what they have there: `load`, `Set`, `pair`
/// and `mask`, which gives `PER_BYTE` bits for each byte of a block.
#[cfg(any(
    all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ),
    all(target_arch = "x86_64", target_feature = "sse2", not(miri))
))]
macro_rules! finders {
    ($feature:literal) => {
        /// `hay` is not shorter than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
            let set = Set::new(set);
            let members = |b: &[u8; BLOCK]| mask(set.members(load(b)));

            let (blocks, _) = hay.as_chunks::<BLOCK>();
            for (i, b) in blocks.iter().enumerate() {
                let m = members(b);
                if m != 0 {
                    return Some(i * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            // the last block again with the rest: what was looked at has no member
            let m = members(hay.last_chunk()?);
            (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE)
        }

        /// `hay` is longer than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn find_pair(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
            let (a, b) = (Set::new(a), Set::new(b));
            let both = |x: &[u8; BLOCK], y: &[u8; BLOCK]| {
                let x = load(x);
                mask(pair(a.members(x), b.members(load(y)), x))
            };

            let (at_a, at_b) = (&hay[..hay.len() - 1], &hay[1..]);
            let (blocks_a, _) = at_a.as_chunks::<BLOCK>();
            let (blocks_b, _) = at_b.as_chunks::<BLOCK>();
            for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate() {
                let m = both(x, y);
                if m != 0 {
                    return Some(i * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            let m = both(at_a.last_chunk()?, at_b.last_chunk()?);
            (m != 0).then(|| at_a.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE)
        }

        /// `hay` is not shorter than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn rfind(set: &BitSet, hay: &[u8]) -> Option<usize> {
            let set = Set::new(set);
            let members = |b: &[u8; BLOCK]| mask(set.members(load(b)));

            let (rest, blocks) = hay.as_rchunks::<BLOCK>();
            for (i, b) in blocks.iter().enumerate().rev() {
                let m = members(b);
                if m != 0 {
                    return Some(rest.len() + i * BLOCK + m.ilog2() as usize / PER_BYTE);
                }
            }
            let m = members(hay.first_chunk()?);
            (m != 0).then(|| m.ilog2() as usize / PER_BYTE)
        }

        /// `hay` is longer than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn rfind_pair(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
            let (a, b) = (Set::new(a), Set::new(b));
            let both = |x: &[u8; BLOCK], y: &[u8; BLOCK]| {
                let x = load(x);
                mask(pair(a.members(x), b.members(load(y)), x))
            };

            let (at_a, at_b) = (&hay[..hay.len() - 1], &hay[1..]);
            let (rest, blocks_a) = at_a.as_rchunks::<BLOCK>();
            let (_, blocks_b) = at_b.as_rchunks::<BLOCK>();
            for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate().rev() {
                let m = both(x, y);
                if m != 0 {
                    return Some(rest.len() + i * BLOCK + m.ilog2() as usize / PER_BYTE);
                }
            }
            let m = both(at_a.first_chunk()?, at_b.first_chunk()?);
            (m != 0).then(|| m.ilog2() as usize / PER_BYTE)
        }
    };
}
#[cfg(any(
    all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ),
    all(target_arch = "x86_64", target_feature = "sse2", not(miri))
))]
use finders;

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

    const PER_BYTE: usize = 4;

    /// A set as 32 bytes: byte `c >> 3` has the bit `c & 7`.
    struct Set(uint8x16x2_t);

    impl Set {
        #[inline]
        #[target_feature(enable = "neon")]
        fn new(set: &BitSet) -> Self {
            Self(uint8x16x2_t(
                vreinterpretq_u8_u32(load_words(&[set[0], set[1], set[2], set[3]])),
                vreinterpretq_u8_u32(load_words(&[set[4], set[5], set[6], set[7]])),
            ))
        }

        /// All bits of each byte that is in the set.
        #[inline]
        #[target_feature(enable = "neon")]
        fn members(&self, v: uint8x16_t) -> uint8x16_t {
            let bits = load(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
            let row = vqtbl2q_u8(self.0, vshrq_n_u8::<3>(v));
            vtstq_u8(row, vqtbl1q_u8(bits, vandq_u8(v, vdupq_n_u8(7))))
        }
    }

    /// Those of `a` that are also of `b` or, in `v`, not ASCII.
    #[inline]
    #[target_feature(enable = "neon")]
    fn pair(a: uint8x16_t, b: uint8x16_t, v: uint8x16_t) -> uint8x16_t {
        vandq_u8(a, vorrq_u8(b, vcgeq_u8(v, vdupq_n_u8(0x80))))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn mask(m: uint8x16_t) -> u64 {
        vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
            m,
        ))))
    }

    super::finders!("neon");

    /// As `find_two_by_words`; the slices are not shorter than a block.
    #[target_feature(enable = "neon")]
    pub(super) fn find_two(
        a: u8,
        b: u8,
        at_a: &[u8],
        at_b: &[u8],
        is_at: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let (a, b) = (vdupq_n_u8(a), vdupq_n_u8(b));
        // four bits for each place of the block, set where both bytes are
        let both = |x: &[u8; BLOCK], y: &[u8; BLOCK]| {
            let m = vandq_u8(vceqq_u8(load(x), a), vceqq_u8(load(y), b));
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                m,
            ))))
        };
        let look = |p: usize, mut m: u64| {
            while m != 0 {
                let bit = m.trailing_zeros() / 4;
                if is_at(p + bit as usize) {
                    return Some(p + bit as usize);
                }
                m &= !(15 << (bit * 4));
            }
            None
        };
        let (blocks_a, _) = at_a.as_chunks::<BLOCK>();
        let (blocks_b, _) = at_b.as_chunks::<BLOCK>();
        for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate() {
            let m = both(x, y);
            if m != 0 {
                let found = look(i * BLOCK, m);
                if found.is_some() {
                    return found;
                }
            }
        }
        look(
            at_a.len() - BLOCK,
            both(at_a.last_chunk()?, at_b.last_chunk()?),
        )
    }

    /// As `rfind_two_by_words`; the slices are not shorter than a block.
    #[target_feature(enable = "neon")]
    pub(super) fn rfind_two(
        a: u8,
        b: u8,
        at_a: &[u8],
        at_b: &[u8],
        is_at: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let (a, b) = (vdupq_n_u8(a), vdupq_n_u8(b));
        // four bits for each place of the block, set where both bytes are
        let both = |x: &[u8; BLOCK], y: &[u8; BLOCK]| {
            let m = vandq_u8(vceqq_u8(load(x), a), vceqq_u8(load(y), b));
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                m,
            ))))
        };
        let look = |p: usize, mut m: u64| {
            while m != 0 {
                let bit = m.ilog2() / 4;
                if is_at(p + bit as usize) {
                    return Some(p + bit as usize);
                }
                m &= !(15u64 << (bit * 4));
            }
            None
        };
        let (rest, blocks_a) = at_a.as_rchunks::<BLOCK>();
        let (_, blocks_b) = at_b.as_rchunks::<BLOCK>();
        for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate().rev() {
            let m = both(x, y);
            if m != 0 {
                let found = look(rest.len() + i * BLOCK, m);
                if found.is_some() {
                    return found;
                }
            }
        }
        if rest.is_empty() {
            return None;
        }
        let mask = (1u64 << (rest.len() * 4)) - 1;
        look(0, both(at_a.first_chunk()?, at_b.first_chunk()?) & mask)
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn load_words(w: &[u32; 4]) -> uint32x4_t {
        // SAFETY: `w` is 4 readable words.
        unsafe { vld1q_u32(w.as_ptr()) }
    }

    #[target_feature(enable = "neon")]
    pub(super) fn find_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = vdupq_n_u8(c);
        let found = |b: &[u8; BLOCK]| mask(vceqq_u8(load(b), target));
        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = found(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
            }
        }
        let m = found(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE)
    }

    #[target_feature(enable = "neon")]
    pub(super) fn rfind_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = vdupq_n_u8(c);
        let found = |b: &[u8; BLOCK]| mask(vceqq_u8(load(b), target));
        let (rest, blocks) = hay.as_rchunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate().rev() {
            let m = found(b);
            if m != 0 {
                return Some(rest.len() + i * BLOCK + m.ilog2() as usize / PER_BYTE);
            }
        }
        let m = found(hay.first_chunk()?);
        (m != 0).then(|| m.ilog2() as usize / PER_BYTE)
    }

    #[target_feature(enable = "neon")]
    pub(super) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
        let target = vdupq_n_u8(c);
        let (blocks, tail) = hay.as_chunks::<BLOCK>();
        let mut off = 0usize;
        let mut total = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u64;

        for group in blocks.chunks(255) {
            let mut acc = vdupq_n_u8(0);
            for b in group {
                let eq = vceqq_u8(load(b), target);
                acc = vsubq_u8(acc, eq);
                let m = mask(eq);
                let has = m != 0;
                last_block = if has { off } else { last_block };
                last_mask = if has { m } else { last_mask };
                off += BLOCK;
            }
            total += usize::from(vaddlvq_u8(acc));
        }
        let mut last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize / PER_BYTE);
        for (i, &b) in tail.iter().enumerate() {
            if b == c {
                total += 1;
                last = Some(off + i);
            }
        }
        (total, last)
    }

    #[target_feature(enable = "neon")]
    pub(super) fn scan_utf8_any(hay: &[u8], stop: Option<u8>) -> (usize, usize) {
        let c_c0 = vdupq_n_u8(0xc0);
        let c_e0 = vdupq_n_u8(0xe0);
        let c_f0 = vdupq_n_u8(0xf0);
        let c_f5 = vdupq_n_u8(0xf5);
        let c_m64 = vdupq_n_s8(-64);
        let stop_v = vdupq_n_u8(stop.unwrap_or(0xff));

        let mut prev = vdupq_n_u8(0);
        let mut off = 0usize;
        let mut total = 0usize;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        'outer: for group in blocks.chunks(255) {
            let mut acc = vdupq_n_u8(0);
            for b in group {
                let v = load(b);
                let is_cont = vcltq_s8(vreinterpretq_s8_u8(v), c_m64);
                let v1 = vextq_u8::<15>(prev, v);
                let v2 = vextq_u8::<14>(prev, v);
                let v3 = vextq_u8::<13>(prev, v);
                let exp = vorrq_u8(
                    vorrq_u8(vcgeq_u8(v1, c_c0), vcgeq_u8(v2, c_e0)),
                    vcgeq_u8(v3, c_f0),
                );
                let bad = vorrq_u8(vcgeq_u8(v, c_f5), vceqq_u8(v, stop_v));
                let err = vorrq_u8(bad, veorq_u8(is_cont, exp));
                if vmaxvq_u8(err) != 0 {
                    total += usize::from(vaddlvq_u8(acc));
                    break 'outer;
                }
                acc = vsubq_u8(acc, vmvnq_u8(is_cont));
                prev = v;
                off += BLOCK;
            }
            total += usize::from(vaddlvq_u8(acc));
        }
        let start = super::utf8_rollback(hay, off);
        (start, total - usize::from(start < off))
    }

    #[target_feature(enable = "neon")]
    pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, ml: bool) -> (usize, usize, Option<usize>) {
        let c_c0 = vdupq_n_u8(0xc0);
        let c_e0 = vdupq_n_u8(0xe0);
        let c_f0 = vdupq_n_u8(0xf0);
        let c_f5 = vdupq_n_u8(0xf5);
        let c_m64 = vdupq_n_s8(-64);
        let stop_v = vdupq_n_u8(if ml { 0xff } else { b'\n' });
        let target = vdupq_n_u8(c);

        let mut prev = vdupq_n_u8(0);
        let mut off = 0usize;
        let mut times = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u64;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        'outer: for group in blocks.chunks(255) {
            let mut acc = vdupq_n_u8(0);
            for b in group {
                let v = load(b);
                let is_cont = vcltq_s8(vreinterpretq_s8_u8(v), c_m64);
                let v1 = vextq_u8::<15>(prev, v);
                let v2 = vextq_u8::<14>(prev, v);
                let v3 = vextq_u8::<13>(prev, v);
                let exp = vorrq_u8(
                    vorrq_u8(vcgeq_u8(v1, c_c0), vcgeq_u8(v2, c_e0)),
                    vcgeq_u8(v3, c_f0),
                );
                let bad = vorrq_u8(vcgeq_u8(v, c_f5), vceqq_u8(v, stop_v));
                let err = vorrq_u8(bad, veorq_u8(is_cont, exp));
                if vmaxvq_u8(err) != 0 {
                    times += usize::from(vaddlvq_u8(acc));
                    break 'outer;
                }
                let eq = vceqq_u8(v, target);
                acc = vsubq_u8(acc, eq);
                let m = mask(eq);
                let has = m != 0;
                last_block = if has { off } else { last_block };
                last_mask = if has { m } else { last_mask };
                prev = v;
                off += BLOCK;
            }
            times += usize::from(vaddlvq_u8(acc));
        }
        let start = super::utf8_rollback(hay, off);
        if start < off && hay[start] == c {
            times -= 1;
            let last = if times == 0 {
                None
            } else {
                super::rfind_byte(c, &hay[..start])
            };
            (start, times, last)
        } else {
            let last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize / PER_BYTE);
            (start, times, last)
        }
    }
}

/// `find_two` of the modules below, for blocks of `BLOCK` bytes. The last argument gives a bit for
/// each place of a block, set where both bytes are.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
macro_rules! find_two_with {
    ($feature:literal, $splat:ident, |$x:ident, $y:ident, $a:ident, $b:ident| $both:expr) => {
        /// As `find_two_by_words`; the slices are not shorter than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn find_two(
            a: u8,
            b: u8,
            at_a: &[u8],
            at_b: &[u8],
            is_at: impl Fn(usize) -> bool,
        ) -> Option<usize> {
            let ($a, $b) = ($splat(a as i8), $splat(b as i8));
            let both = |$x: &[u8; BLOCK], $y: &[u8; BLOCK]| $both as u32;
            let look = |p: usize, mut m: u32| {
                while m != 0 {
                    let p = p + m.trailing_zeros() as usize;
                    if is_at(p) {
                        return Some(p);
                    }
                    m &= m - 1;
                }
                None
            };
            let (blocks_a, _) = at_a.as_chunks::<BLOCK>();
            let (blocks_b, _) = at_b.as_chunks::<BLOCK>();
            for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate() {
                let m = both(x, y);
                if m != 0 {
                    let found = look(i * BLOCK, m);
                    if found.is_some() {
                        return found;
                    }
                }
            }
            look(
                at_a.len() - BLOCK,
                both(at_a.last_chunk()?, at_b.last_chunk()?),
            )
        }

        /// As `rfind_two_by_words`; the slices are not shorter than a block.
        #[target_feature(enable = $feature)]
        pub(super) fn rfind_two(
            a: u8,
            b: u8,
            at_a: &[u8],
            at_b: &[u8],
            is_at: impl Fn(usize) -> bool,
        ) -> Option<usize> {
            let ($a, $b) = ($splat(a as i8), $splat(b as i8));
            let both = |$x: &[u8; BLOCK], $y: &[u8; BLOCK]| $both as u32;
            let look = |p: usize, mut m: u32| {
                while m != 0 {
                    let bit = m.ilog2();
                    if is_at(p + bit as usize) {
                        return Some(p + bit as usize);
                    }
                    m &= !(1u32 << bit);
                }
                None
            };
            let (rest, blocks_a) = at_a.as_rchunks::<BLOCK>();
            let (_, blocks_b) = at_b.as_rchunks::<BLOCK>();
            for (i, (x, y)) in blocks_a.iter().zip(blocks_b).enumerate().rev() {
                let m = both(x, y);
                if m != 0 {
                    let found = look(rest.len() + i * BLOCK, m);
                    if found.is_some() {
                        return found;
                    }
                }
            }
            if rest.is_empty() {
                return None;
            }
            let mask = (1u32 << rest.len()) - 1;
            look(0, both(at_a.first_chunk()?, at_b.first_chunk()?) & mask)
        }
    };
}
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
use find_two_with;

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

    /// CPUID cannot be used in an SGX enclave.
    #[cfg(target_env = "sgx")]
    fn detect() -> u8 {
        NEITHER
    }

    // `__cpuid` is a safe function in newer versions of Rust.
    #[cfg(not(target_env = "sgx"))]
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

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod sse2 {
    use core::arch::x86_64::*;

    pub(super) const BLOCK: usize = 16;

    #[inline]
    #[target_feature(enable = "sse2")]
    fn load(b: &[u8; BLOCK]) -> __m128i {
        // SAFETY: `b` is 16 readable bytes, and the load needs no alignment.
        unsafe { _mm_loadu_si128(b.as_ptr().cast()) }
    }

    super::find_two_with!("sse2", _mm_set1_epi8, |x, y, a, b| {
        _mm_movemask_epi8(_mm_and_si128(
            _mm_cmpeq_epi8(load(x), a),
            _mm_cmpeq_epi8(load(y), b),
        ))
    });

    #[target_feature(enable = "sse2")]
    pub(super) fn find_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = _mm_set1_epi8(c as i8);
        let found = |b: &[u8; BLOCK]| _mm_movemask_epi8(_mm_cmpeq_epi8(load(b), target)) as u32;
        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = found(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize);
            }
        }
        let m = found(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize)
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn rfind_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = _mm_set1_epi8(c as i8);
        let found = |b: &[u8; BLOCK]| _mm_movemask_epi8(_mm_cmpeq_epi8(load(b), target)) as u32;
        let (rest, blocks) = hay.as_rchunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate().rev() {
            let m = found(b);
            if m != 0 {
                return Some(rest.len() + i * BLOCK + m.ilog2() as usize);
            }
        }
        let m = found(hay.first_chunk()?);
        (m != 0).then(|| m.ilog2() as usize)
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
        let target = _mm_set1_epi8(c as i8);
        let (blocks, tail) = hay.as_chunks::<BLOCK>();
        let mut off = 0usize;
        let mut total = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u32;

        for b in blocks {
            let m = _mm_movemask_epi8(_mm_cmpeq_epi8(load(b), target)) as u32;
            total += m.count_ones() as usize;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            off += BLOCK;
        }
        let mut last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize);
        for (i, &b) in tail.iter().enumerate() {
            if b == c {
                total += 1;
                last = Some(off + i);
            }
        }
        (total, last)
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn scan_utf8_any(hay: &[u8], stop: Option<u8>) -> (usize, usize) {
        let bias = _mm_set1_epi8(-128);
        let c63 = _mm_set1_epi8(63);
        let c95 = _mm_set1_epi8(95);
        let c111 = _mm_set1_epi8(111);
        let c116 = _mm_set1_epi8(116);
        let cm64 = _mm_set1_epi8(-64);
        let stop_v = _mm_set1_epi8(stop.unwrap_or(0xff) as i8);

        let mut prev_vb = bias;
        let mut off = 0usize;
        let mut total = 0usize;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        for b in blocks {
            let v = load(b);
            let vb = _mm_xor_si128(v, bias);
            let is_cont = _mm_cmpgt_epi8(cm64, v);
            let vb1 = _mm_or_si128(_mm_slli_si128::<1>(vb), _mm_srli_si128::<15>(prev_vb));
            let vb2 = _mm_or_si128(_mm_slli_si128::<2>(vb), _mm_srli_si128::<14>(prev_vb));
            let vb3 = _mm_or_si128(_mm_slli_si128::<3>(vb), _mm_srli_si128::<13>(prev_vb));
            let exp = _mm_or_si128(
                _mm_or_si128(_mm_cmpgt_epi8(vb1, c63), _mm_cmpgt_epi8(vb2, c95)),
                _mm_cmpgt_epi8(vb3, c111),
            );
            let bad = _mm_or_si128(_mm_cmpgt_epi8(vb, c116), _mm_cmpeq_epi8(v, stop_v));
            let err = _mm_or_si128(bad, _mm_xor_si128(is_cont, exp));
            if _mm_movemask_epi8(err) != 0 {
                break;
            }
            let non_cont = (!_mm_movemask_epi8(is_cont) as u16).count_ones() as usize;
            total += non_cont;
            prev_vb = vb;
            off += BLOCK;
        }
        let start = super::utf8_rollback(hay, off);
        (start, total - usize::from(start < off))
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, ml: bool) -> (usize, usize, Option<usize>) {
        let bias = _mm_set1_epi8(-128);
        let c63 = _mm_set1_epi8(63);
        let c95 = _mm_set1_epi8(95);
        let c111 = _mm_set1_epi8(111);
        let c116 = _mm_set1_epi8(116);
        let cm64 = _mm_set1_epi8(-64);
        let stop_v = _mm_set1_epi8(if ml { -1 } else { b'\n' as i8 });
        let target = _mm_set1_epi8(c as i8);

        let mut prev_vb = bias;
        let mut off = 0usize;
        let mut times = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u32;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        for b in blocks {
            let v = load(b);
            let vb = _mm_xor_si128(v, bias);
            let is_cont = _mm_cmpgt_epi8(cm64, v);
            let vb1 = _mm_or_si128(_mm_slli_si128::<1>(vb), _mm_srli_si128::<15>(prev_vb));
            let vb2 = _mm_or_si128(_mm_slli_si128::<2>(vb), _mm_srli_si128::<14>(prev_vb));
            let vb3 = _mm_or_si128(_mm_slli_si128::<3>(vb), _mm_srli_si128::<13>(prev_vb));
            let exp = _mm_or_si128(
                _mm_or_si128(_mm_cmpgt_epi8(vb1, c63), _mm_cmpgt_epi8(vb2, c95)),
                _mm_cmpgt_epi8(vb3, c111),
            );
            let bad = _mm_or_si128(_mm_cmpgt_epi8(vb, c116), _mm_cmpeq_epi8(v, stop_v));
            let err = _mm_or_si128(bad, _mm_xor_si128(is_cont, exp));
            if _mm_movemask_epi8(err) != 0 {
                break;
            }
            let m = _mm_movemask_epi8(_mm_cmpeq_epi8(v, target)) as u32;
            times += m.count_ones() as usize;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            prev_vb = vb;
            off += BLOCK;
        }
        let start = super::utf8_rollback(hay, off);
        if start < off && hay[start] == c {
            times -= 1;
            let last = if times == 0 {
                None
            } else {
                super::rfind_byte(c, &hay[..start])
            };
            (start, times, last)
        } else {
            let last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize);
            (start, times, last)
        }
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

    const PER_BYTE: usize = 1;

    /// A set as in `avx2`. There is no blend before SSE4.1, but a shuffle gives 0 where the top bit
    /// of the index is set: each half is looked up with that bit set for the bytes of the other one.
    struct Set {
        ascii: __m128i,
        other: __m128i,
    }

    impl Set {
        #[inline]
        #[target_feature(enable = "ssse3")]
        fn new(set: &BitSet) -> Self {
            let w = set.map(|w| w as i32);
            Self {
                ascii: _mm_setr_epi32(w[0], w[1], w[2], w[3]),
                other: _mm_setr_epi32(w[4], w[5], w[6], w[7]),
            }
        }

        /// All bits of each byte that is in the set.
        #[inline]
        #[target_feature(enable = "ssse3")]
        fn members(&self, v: __m128i) -> __m128i {
            let bits = _mm_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
            let (row_mask, low, top) = (_mm_set1_epi8(15), _mm_set1_epi8(7), _mm_set1_epi8(-128));
            let row = _mm_and_si128(_mm_srli_epi16::<3>(v), row_mask);
            let row = _mm_or_si128(row, _mm_and_si128(v, top));
            let row = _mm_or_si128(
                _mm_shuffle_epi8(self.ascii, row),
                _mm_shuffle_epi8(self.other, _mm_xor_si128(row, top)),
            );
            let bit = _mm_shuffle_epi8(bits, _mm_and_si128(v, low));
            _mm_cmpeq_epi8(_mm_and_si128(row, bit), bit)
        }
    }

    /// Those of `a` that are also of `b` or, in `v`, not ASCII. Of each byte the top bit counts.
    #[inline]
    #[target_feature(enable = "ssse3")]
    fn pair(a: __m128i, b: __m128i, v: __m128i) -> __m128i {
        _mm_and_si128(a, _mm_or_si128(b, v))
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    fn mask(m: __m128i) -> u32 {
        _mm_movemask_epi8(m) as u32
    }

    super::finders!("ssse3");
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

    super::find_two_with!("avx2", _mm256_set1_epi8, |x, y, a, b| {
        _mm256_movemask_epi8(_mm256_and_si256(
            _mm256_cmpeq_epi8(load(x), a),
            _mm256_cmpeq_epi8(load(y), b),
        ))
    });

    const PER_BYTE: usize = 1;

    /// A set as bytes: byte `c >> 3` has the bit `c & 7`. A shuffle looks up 16 of them, so there is
    /// one for the bytes below 0x80 and one for the others.
    struct Set {
        ascii: __m256i,
        other: __m256i,
    }

    impl Set {
        #[inline]
        #[target_feature(enable = "avx2")]
        fn new(set: &BitSet) -> Self {
            let w = set.map(|w| w as i32);
            Self {
                ascii: _mm256_broadcastsi128_si256(_mm_setr_epi32(w[0], w[1], w[2], w[3])),
                other: _mm256_broadcastsi128_si256(_mm_setr_epi32(w[4], w[5], w[6], w[7])),
            }
        }

        /// All bits of each byte that is in the set.
        #[inline]
        #[target_feature(enable = "avx2")]
        fn members(&self, v: __m256i) -> __m256i {
            let bits = _mm256_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
            let (row_mask, low) = (_mm256_set1_epi8(15), _mm256_set1_epi8(7));
            let row = _mm256_and_si256(_mm256_srli_epi16::<3>(v), row_mask);
            let row = _mm256_blendv_epi8(
                _mm256_shuffle_epi8(self.ascii, row),
                _mm256_shuffle_epi8(self.other, row),
                v,
            );
            let bit = _mm256_shuffle_epi8(bits, _mm256_and_si256(v, low));
            _mm256_cmpeq_epi8(_mm256_and_si256(row, bit), bit)
        }
    }

    /// Those of `a` that are also of `b` or, in `v`, not ASCII. Of each byte the top bit counts.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn pair(a: __m256i, b: __m256i, v: __m256i) -> __m256i {
        _mm256_and_si256(a, _mm256_or_si256(b, v))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn mask(m: __m256i) -> u32 {
        _mm256_movemask_epi8(m) as u32
    }

    super::finders!("avx2");

    #[target_feature(enable = "avx2")]
    pub(super) fn find_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = _mm256_set1_epi8(c as i8);
        let found =
            |b: &[u8; BLOCK]| _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32;
        let (blocks, _) = hay.as_chunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate() {
            let m = found(b);
            if m != 0 {
                return Some(i * BLOCK + m.trailing_zeros() as usize);
            }
        }
        let m = found(hay.last_chunk()?);
        (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize)
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn rfind_byte(c: u8, hay: &[u8]) -> Option<usize> {
        let target = _mm256_set1_epi8(c as i8);
        let found =
            |b: &[u8; BLOCK]| _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32;
        let (rest, blocks) = hay.as_rchunks::<BLOCK>();
        for (i, b) in blocks.iter().enumerate().rev() {
            let m = found(b);
            if m != 0 {
                return Some(rest.len() + i * BLOCK + m.ilog2() as usize);
            }
        }
        let m = found(hay.first_chunk()?);
        (m != 0).then(|| m.ilog2() as usize)
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
        let target = _mm256_set1_epi8(c as i8);
        let (blocks, tail) = hay.as_chunks::<BLOCK>();
        let mut off = 0usize;
        let mut total = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u32;

        for b in blocks {
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32;
            total += m.count_ones() as usize;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            off += BLOCK;
        }
        let mut last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize);
        for (i, &b) in tail.iter().enumerate() {
            if b == c {
                total += 1;
                last = Some(off + i);
            }
        }
        (total, last)
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn scan_utf8_any(hay: &[u8], stop: Option<u8>) -> (usize, usize) {
        let bias = _mm256_set1_epi8(-128);
        let c63 = _mm256_set1_epi8(63);
        let c95 = _mm256_set1_epi8(95);
        let c111 = _mm256_set1_epi8(111);
        let c116 = _mm256_set1_epi8(116);
        let cm64 = _mm256_set1_epi8(-64);
        let stop_v = _mm256_set1_epi8(stop.unwrap_or(0xff) as i8);

        let mut prev_vb = bias;
        let mut off = 0usize;
        let mut total = 0usize;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        for b in blocks {
            let v = load(b);
            let vb = _mm256_xor_si256(v, bias);
            let is_cont = _mm256_cmpgt_epi8(cm64, v);
            let bridge = _mm256_permute2x128_si256::<0x21>(prev_vb, vb);
            let vb1 = _mm256_alignr_epi8::<15>(vb, bridge);
            let vb2 = _mm256_alignr_epi8::<14>(vb, bridge);
            let vb3 = _mm256_alignr_epi8::<13>(vb, bridge);
            let exp = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpgt_epi8(vb1, c63), _mm256_cmpgt_epi8(vb2, c95)),
                _mm256_cmpgt_epi8(vb3, c111),
            );
            let bad = _mm256_or_si256(_mm256_cmpgt_epi8(vb, c116), _mm256_cmpeq_epi8(v, stop_v));
            let err = _mm256_or_si256(bad, _mm256_xor_si256(is_cont, exp));
            if _mm256_movemask_epi8(err) != 0 {
                break;
            }
            let non_cont = (!_mm256_movemask_epi8(is_cont) as u32).count_ones() as usize;
            total += non_cont;
            prev_vb = vb;
            off += BLOCK;
        }
        let start = super::utf8_rollback(hay, off);
        (start, total - usize::from(start < off))
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, ml: bool) -> (usize, usize, Option<usize>) {
        let bias = _mm256_set1_epi8(-128);
        let c63 = _mm256_set1_epi8(63);
        let c95 = _mm256_set1_epi8(95);
        let c111 = _mm256_set1_epi8(111);
        let c116 = _mm256_set1_epi8(116);
        let cm64 = _mm256_set1_epi8(-64);
        let stop_v = _mm256_set1_epi8(if ml { -1 } else { b'\n' as i8 });
        let target = _mm256_set1_epi8(c as i8);

        let mut prev_vb = bias;
        let mut off = 0usize;
        let mut times = 0usize;
        let mut last_block = 0usize;
        let mut last_mask = 0u32;
        let (blocks, _) = hay.as_chunks::<BLOCK>();

        for b in blocks {
            let v = load(b);
            let vb = _mm256_xor_si256(v, bias);
            let is_cont = _mm256_cmpgt_epi8(cm64, v);
            let bridge = _mm256_permute2x128_si256::<0x21>(prev_vb, vb);
            let vb1 = _mm256_alignr_epi8::<15>(vb, bridge);
            let vb2 = _mm256_alignr_epi8::<14>(vb, bridge);
            let vb3 = _mm256_alignr_epi8::<13>(vb, bridge);
            let exp = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpgt_epi8(vb1, c63), _mm256_cmpgt_epi8(vb2, c95)),
                _mm256_cmpgt_epi8(vb3, c111),
            );
            let bad = _mm256_or_si256(_mm256_cmpgt_epi8(vb, c116), _mm256_cmpeq_epi8(v, stop_v));
            let err = _mm256_or_si256(bad, _mm256_xor_si256(is_cont, exp));
            if _mm256_movemask_epi8(err) != 0 {
                break;
            }
            let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, target)) as u32;
            times += m.count_ones() as usize;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            prev_vb = vb;
            off += BLOCK;
        }
        let start = super::utf8_rollback(hay, off);
        if start < off && hay[start] == c {
            times -= 1;
            let last = if times == 0 {
                None
            } else {
                super::rfind_byte(c, &hay[..start])
            };
            (start, times, last)
        } else {
            let last = (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize);
            (start, times, last)
        }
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
    fn finds_the_last_place() {
        let lens = if cfg!(miri) { 40 } else { 140 };
        for len in 0..lens {
            for start in 0..if cfg!(miri) { 1 } else { 33 } {
                for at in 0..=len {
                    // from `at` down, and in the bytes around the slice as well
                    let mut buf = alloc::vec![b'.'; start + len + 40];
                    buf[..start + at].fill(0x43);
                    buf[start + len..].fill(0x43);
                    let mut set = BitSet::default();
                    bitset_set_bit(&mut set, 0x43);
                    let hay = &buf[start..start + len];
                    assert_eq!(rfind(&set, hay), at.checked_sub(1), "{len} {start} {at}");
                    // the last byte only counts as one that comes after
                    let pair = at.min(len.saturating_sub(1)).checked_sub(1);
                    assert_eq!(rfind_pair(&set, &[!0; 8], hay), pair, "{len} {start} {at}");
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
            let mut other = BitSet::default();
            for _ in 0..1 + i % 40 {
                bitset_set_bit(&mut other, next() & 0xff);
            }
            let want = find_pair_bytewise(&set, &other, &hay);
            assert_eq!(find_pair(&set, &other, &hay), want);
            let last = rfind_bytewise(&set, &hay);
            assert_eq!(rfind(&set, &hay), last);
            let last_pair = rfind_pair_bytewise(&set, &other, &hay);
            assert_eq!(rfind_pair(&set, &other, &hay), last_pair);
            // which get only what is too short for AVX2 where there is AVX2
            #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
            if x86::level() >= x86::SSSE3 && hay.len() > ssse3::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has SSSE3.
                unsafe {
                    assert_eq!(ssse3::rfind(&set, &hay), last);
                    assert_eq!(ssse3::rfind_pair(&set, &other, &hay), last_pair);
                }
            }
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

    #[test]
    fn byte_scanners_agree_with_bytewise() {
        let mut x = 19u32;
        let mut next = || {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            x >> 16
        };
        for c in [0u8, b'\n', b'a', 0x7f, 0x80, 0xbf, 0xc0, 0xe6, 0xf4, 0xff] {
            for len in 0..if cfg!(miri) { 40 } else { 80 } {
                let mut hay = alloc::vec![c ^ 0x55; len];
                assert_eq!(find_byte(c, &hay), None);
                assert_eq!(rfind_byte(c, &hay), None);
                assert_eq!(count_and_last_byte(c, &hay), (0, None));
                if len > 0 {
                    for at in [0, len / 2, len - 1] {
                        hay.fill(c ^ 0x55);
                        hay[at] = c;
                        assert_eq!(find_byte(c, &hay), Some(at));
                        assert_eq!(rfind_byte(c, &hay), Some(at));
                        assert_eq!(count_and_last_byte(c, &hay), (1, Some(at)));
                    }
                }
            }
        }
        // Exercises NEON's 255-block accumulator flush as well (> 4080 bytes).
        if !cfg!(miri) {
            let mut big = alloc::vec![b'x'; 5000];
            for i in (0..big.len()).step_by(3) {
                big[i] = 0xe6;
            }
            assert_eq!(
                count_and_last_byte(0xe6, &big),
                count_and_last_byte_bytewise(0xe6, &big)
            );
        }
        for _ in 0..if cfg!(miri) { 50 } else { 5_000 } {
            let c = next() as u8;
            let hay: Vec<u8> = (0..next() % 200).map(|_| next() as u8).collect();
            assert_eq!(find_byte(c, &hay), hay.iter().position(|&d| d == c));
            assert_eq!(rfind_byte(c, &hay), hay.iter().rposition(|&d| d == c));
            assert_eq!(
                count_and_last_byte(c, &hay),
                count_and_last_byte_bytewise(c, &hay)
            );
        }
    }

    #[test]
    fn utf8_scanners_agree_with_scalar() {
        fn check(hay: &[u8], c: u8, ml: bool) {
            let stop = if ml { None } else { Some(b'\n') };
            let (done, n) = scan_utf8_any(hay, stop);
            assert!(done <= hay.len());
            let mut p = 0;
            let mut chars = 0;
            while p < done {
                let b = hay[p];
                if b < 0x80 {
                    assert_ne!(Some(b), stop, "stopped byte in prefix at {p}");
                    p += 1;
                } else {
                    let len = match hay[p..done] {
                        [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                        [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                        [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                        _ => panic!("non-clean utf8 in prefix at {p}: {:?}", &hay[p..done]),
                    };
                    p += len;
                }
                chars += 1;
            }
            assert_eq!(p, done);
            assert_eq!(n, chars);

            if c & 0xc0 != 0x80 {
                let (p_done, p_count, p_last) = scan_utf8_peek(hay, c, ml);
                assert_eq!(p_done, done);
                let (want_count, want_last) = count_and_last_byte_bytewise(c, &hay[..p_done]);
                assert_eq!((p_count, p_last), (want_count, want_last));
                #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
                if hay.len() >= sse2::BLOCK {
                    #[allow(unsafe_code)]
                    // SAFETY: the target has SSE2.
                    let (s_done, s_n) = unsafe { sse2::scan_utf8_any(hay, stop) };
                    assert!(s_done <= hay.len());
                    assert_eq!(
                        s_n,
                        hay[..s_done].iter().filter(|&&b| b & 0xc0 != 0x80).count()
                    );
                    #[allow(unsafe_code)]
                    // SAFETY: the target has SSE2.
                    let (sp_done, sp_count, sp_last) = unsafe { sse2::scan_utf8_peek(hay, c, ml) };
                    assert_eq!(sp_done, s_done);
                    let (w_count, w_last) = count_and_last_byte_bytewise(c, &hay[..sp_done]);
                    assert_eq!((sp_count, sp_last), (w_count, w_last));
                }
            }
        }

        // Straddling 2/3/4-byte chars at every offset around 16- and 32-byte boundaries,
        // including when the straddling char's lead byte equals `c`.
        let samples: &[&[u8]] = &[
            b"a",
            "é".as_bytes(),
            "漢".as_bytes(),
            "😀".as_bytes(),
            &[0xc0, 0x80],
            &[0xed, 0xa0, 0x80],
        ];
        let trailers: &[&[u8]] = &[
            b"",
            b"\n",
            b"a",
            &[0x80],
            &[0xe6],
            &[0xe6, 0x80],
            &[0xe6, b'a', b'b'],
            &[0xf5, 0x80, 0x80, 0x80],
            &[0xff],
        ];
        for lead in 0..=if cfg!(miri) { 20 } else { 36 } {
            for &mid in samples {
                for &tail in trailers {
                    let mut buf = alloc::vec![b'a'; lead];
                    buf.extend_from_slice(mid);
                    buf.extend_from_slice(tail);
                    for &c in &[b'a', b'\n', 0xc3, 0xe6, 0xf0, 0xff] {
                        check(&buf, c, false);
                        check(&buf, c, true);
                    }
                    // Also with a second matching char before the straddling char.
                    if lead >= 4 {
                        buf[0..3].copy_from_slice("漢".as_bytes());
                        check(&buf, 0xe6, false);
                        check(&buf, 0xe6, true);
                    }
                }
            }
        }

        // Long valid UTF-8 (> 255 * 16 bytes) to exercise accumulator flushes.
        if !cfg!(miri) {
            let long: Vec<u8> = "あ漢é😀x\n".repeat(400).into_bytes();
            for &c in &[b'x', 0xc3, 0xe3, 0xe6, 0xf0] {
                check(&long, c, false);
                check(&long, c, true);
            }
            let long_no_nl: Vec<u8> = "あ漢é😀x".repeat(500).into_bytes();
            for &c in &[b'x', 0xc3, 0xe3, 0xe6, 0xf0] {
                check(&long_no_nl, c, false);
                check(&long_no_nl, c, true);
            }
        }
    }

    #[test]
    fn rfind_exact_agrees_with_naive() {
        let mut x = 98765u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as usize % n
        };
        let bytes = [b'a', b'b', b'c', 0x00, 0x01, 0x7f, 0x80, 0xff];
        for _ in 0..if cfg!(miri) { 100 } else { 40_000 } {
            let kinds = 1 + next(bytes.len());
            let hay: Vec<u8> = (0..next(160)).map(|_| bytes[next(kinds)]).collect();
            let target: Vec<u8> = (0..1 + next(8)).map(|_| bytes[next(kinds)]).collect();
            let i = next(target.len());
            let j = i + next(target.len() - i);
            let pair = (i as u8, j as u8);
            let want = hay
                .len()
                .checked_sub(target.len())
                .and_then(|max_p| (0..=max_p).rev().find(|&p| hay[p..].starts_with(&target)));
            assert_eq!(
                rfind_exact(&target, pair, &hay),
                want,
                "{target:?} {pair:?} {hay:?}"
            );
            if let Some(places) = (hay.len() + 1).checked_sub(target.len()) {
                let (at_a, at_b) = (&hay[i..i + places], &hay[j..j + places]);
                let is_at = |p: usize| starts_with(&hay[p..], &target);
                let by_words = rfind_two_by_words(target[i], target[j], at_a, at_b, is_at);
                assert_eq!(by_words, want, "words {target:?} {pair:?} {hay:?}");
                #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
                if places >= sse2::BLOCK {
                    #[allow(unsafe_code)]
                    // SAFETY: the target has SSE2.
                    let by_sse2 =
                        unsafe { sse2::rfind_two(target[i], target[j], at_a, at_b, is_at) };
                    assert_eq!(by_sse2, want, "sse2 {target:?} {pair:?} {hay:?}");
                }
            }
        }
    }
}

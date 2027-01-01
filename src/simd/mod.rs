//! Looking for a byte of a set at many places at once: NEON on aarch64, AVX-512, AVX2 or SSSE3
//! on x86_64 where the processor has them, and a byte at a time elsewhere.
//!
//! # Safety
//!
//! The only unsafe operations are loads of whole blocks, each from a slice of exactly that length,
//! and calls of functions for processor features that are known to be there.

use crate::types::{bitset_at, BitSet};

mod teddy;
pub(crate) use teddy::Teddy;

/// The offset of the first position in `hay` that matches at least one bucket of `teddy`.
#[inline(never)]
pub(crate) fn find_teddy(teddy: &Teddy, hay: &[u8]) -> Option<usize> {
    let k = teddy.len();
    let places = hay.len().checked_sub(k - 1)?;
    if places == 0 {
        return None;
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if places >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_teddy(teddy, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if places >= ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX2 && places >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2 and the system saves its registers.
            return unsafe { avx2::find_teddy(teddy, hay) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::find_teddy(teddy, hay) };
        }
    }
    teddy::find_scalar(teddy, hay)
}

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
        if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
            return unsafe { avx512::find(set, hay) };
        }
        if level >= x86::AVX2 && hay.len() >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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

/// If `words` (the ASCII half of a `BitSet`) has at most two bits set, returns them.
#[inline]
pub(crate) fn up_to_two_ascii(words: &[u32; 4]) -> Option<(Option<u8>, Option<u8>)> {
    let count = words[0].count_ones()
        + words[1].count_ones()
        + words[2].count_ones()
        + words[3].count_ones();
    if count > 2 {
        return None;
    }
    if count == 0 {
        return Some((None, None));
    }
    let mut c1 = None;
    let mut c2 = None;
    for (w, &bits) in words.iter().enumerate() {
        let mut bits = bits;
        while bits != 0 {
            let b = (w as u8) * 32 + bits.trailing_zeros() as u8;
            if c1.is_none() {
                c1 = Some(b);
            } else {
                c2 = Some(b);
            }
            bits &= bits - 1;
        }
    }
    Some((c1, c2))
}

/// The offset of the first byte of `hay` that is in `a` and that a byte in `b` comes after, or
/// that is in `a` and not ASCII. The last byte only counts as one that comes after.
#[inline(never)]
pub(crate) fn find_pair(a: &BitSet, b: &BitSet, hay: &[u8]) -> Option<usize> {
    if *b == [!0; 8] {
        return hay
            .get(..hay.len().checked_sub(1)?)
            .and_then(|h| find(a, h));
    }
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
        if level >= x86::AVX512VBMI && hay.len() > avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
            return unsafe { avx512::find_pair(a, b, hay) };
        }
        if level >= x86::AVX2 && hay.len() > avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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
        if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
            return unsafe { avx512::rfind(set, hay) };
        }
        if level >= x86::AVX2 && hay.len() >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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
    if *b == [!0; 8] {
        return hay
            .get(..hay.len().checked_sub(1)?)
            .and_then(|h| rfind(a, h));
    }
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
        if level >= x86::AVX512VBMI && hay.len() > avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
            return unsafe { avx512::rfind_pair(a, b, hay) };
        }
        if level >= x86::AVX2 && hay.len() > avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
            return unsafe { avx2::find_byte(c, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::find_byte(c, hay) };
    }
    if hay.len() >= 8 {
        return find_byte_swar(c, hay);
    }
    hay.iter().position(|&d| d == c)
}

fn find_byte_swar(c: u8, hay: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = LO << 7;
    let splat = LO * u64::from(c);
    let (blocks, rest) = hay.as_chunks::<8>();
    for (i, b) in blocks.iter().enumerate() {
        let x = u64::from_le_bytes(*b) ^ splat;
        let m = x.wrapping_sub(LO) & !x & HI;
        if m != 0 {
            return Some(i * 8 + m.trailing_zeros() as usize / 8);
        }
    }
    if !rest.is_empty() {
        let x = u64::from_le_bytes(*hay.last_chunk::<8>()?) ^ splat;
        let m = x.wrapping_sub(LO) & !x & HI;
        if m != 0 {
            return Some(hay.len() - 8 + m.trailing_zeros() as usize / 8);
        }
    }
    None
}

/// The offset of the first byte in `hay` that is not `c`.
#[inline(never)]
pub(crate) fn find_not_byte(c: u8, hay: &[u8]) -> Option<usize> {
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_not_byte(c, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
            return unsafe { avx2::find_not_byte(c, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::find_not_byte(c, hay) };
    }
    if hay.len() >= 8 {
        return find_not_byte_swar(c, hay);
    }
    hay.iter().position(|&d| d != c)
}

fn find_not_byte_swar(c: u8, hay: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    let splat = LO * u64::from(c);
    let (blocks, rest) = hay.as_chunks::<8>();
    for (i, b) in blocks.iter().enumerate() {
        let x = u64::from_le_bytes(*b) ^ splat;
        if x != 0 {
            return Some(i * 8 + x.trailing_zeros() as usize / 8);
        }
    }
    if !rest.is_empty() {
        let x = u64::from_le_bytes(*hay.last_chunk::<8>()?) ^ splat;
        if x != 0 {
            return Some(hay.len() - 8 + x.trailing_zeros() as usize / 8);
        }
    }
    None
}

/// The offset of the first byte in `hay` that is non-ASCII (`>= 0x80`) or equals `c1` or `c2`.
#[inline(never)]
pub(crate) fn find_non_ascii_or_bytes(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    let c1 = c1.filter(|&b| b < 0x80);
    let c2 = c2.filter(|&b| b < 0x80);
    let (c1, c2) = match (c1, c2) {
        (None, Some(b)) => (Some(b), None),
        (Some(a), Some(b)) if a == b => (Some(a), None),
        other => other,
    };
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::find_non_ascii_or_bytes(c1, c2, hay) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
            return unsafe { avx2::find_non_ascii_or_bytes(c1, c2, hay) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::find_non_ascii_or_bytes(c1, c2, hay) };
    }
    if hay.len() >= 8 {
        return find_non_ascii_or_bytes_swar(c1, c2, hay);
    }
    find_non_ascii_or_bytes_bytewise(c1, c2, hay)
}

fn find_non_ascii_or_bytes_swar(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = LO << 7;
    macro_rules! scan {
        ($marks:expr) => {{
            let marks = $marks;
            let (blocks, rest) = hay.as_chunks::<8>();
            for (i, b) in blocks.iter().enumerate() {
                let m = marks(u64::from_le_bytes(*b));
                if m != 0 {
                    return Some(i * 8 + m.trailing_zeros() as usize / 8);
                }
            }
            if !rest.is_empty() {
                let m = marks(u64::from_le_bytes(*hay.last_chunk::<8>()?));
                if m != 0 {
                    return Some(hay.len() - 8 + m.trailing_zeros() as usize / 8);
                }
            }
            None
        }};
    }
    match (c1, c2) {
        (None, _) => scan!(|w: u64| w & HI),
        (Some(a), None) => {
            let sa = LO * u64::from(a);
            scan!(|w: u64| {
                let xa = w ^ sa;
                (w & HI) | (xa.wrapping_sub(LO) & !xa & HI)
            })
        }
        (Some(a), Some(b)) => {
            let (sa, sb) = (LO * u64::from(a), LO * u64::from(b));
            scan!(|w: u64| {
                let xa = w ^ sa;
                let xb = w ^ sb;
                (w & HI) | (xa.wrapping_sub(LO) & !xa & HI) | (xb.wrapping_sub(LO) & !xb & HI)
            })
        }
    }
}

fn find_non_ascii_or_bytes_bytewise(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    hay.iter()
        .position(|&b| b >= 0x80 || Some(b) == c1 || Some(b) == c2)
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
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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
        if hay.len() >= avx2::BLOCK {
            let level = x86::level();
            if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
                return unsafe { avx512::count_and_last_byte(c, hay) };
            }
            if level >= x86::AVX2 {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
                return unsafe { avx2::count_and_last_byte(c, hay) };
            }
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
        if hay.len() >= avx2::BLOCK {
            let level = x86::level();
            if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
                return unsafe { avx512::scan_utf8_any(hay, stop) };
            }
            if level >= x86::AVX2 {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
                return unsafe { avx2::scan_utf8_any(hay, stop) };
            }
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::scan_utf8_any(hay, stop) };
    }
    let _ = (hay, stop);
    (0, 0)
}

/// Scans a prefix of `hay` that is structurally clean UTF-8 and contains no byte `== stop` (when
/// `Some`), simultaneously counting occurrences of `c` and finding the last one. `c` must not be a
/// UTF-8 continuation byte (`c & 0xc0 != 0x80`), so every match in clean UTF-8 is a character
/// start. Returns `(bytes_consumed, count, last)` strictly for `hay[..bytes_consumed]`.
#[inline(never)]
pub(crate) fn scan_utf8_peek(hay: &[u8], c: u8, stop: Option<u8>) -> (usize, usize, Option<usize>) {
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
        return unsafe { neon::scan_utf8_peek(hay, c, stop) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK {
            let level = x86::level();
            if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
                return unsafe { avx512::scan_utf8_peek(hay, c, stop) };
            }
            if level >= x86::AVX2 {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
                return unsafe { avx2::scan_utf8_peek(hay, c, stop) };
            }
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::scan_utf8_peek(hay, c, stop) };
    }
    let _ = (hay, c, stop);
    (0, 0, None)
}

/// Scans a prefix of `hay` that is structurally clean UTF-8 with no character start in `stop`,
/// returning `(bytes_consumed, char_count)` ending on a character boundary.
#[inline(never)]
pub(crate) fn scan_utf8_set(hay: &[u8], stop: &BitSet) -> (usize, usize) {
    // Only non-continuation bytes below 0xf5 can start a structurally clean UTF-8 character.
    let active = [
        stop[0],
        stop[1],
        stop[2],
        stop[3],
        0,
        0,
        stop[6],
        stop[7] & 0x001f_ffff,
    ];
    let count: u32 = active.iter().map(|w| w.count_ones()).sum();
    if count == 0 {
        return scan_utf8_any(hay, None);
    }
    if count <= 2 {
        let mut c1 = 0u8;
        let mut c2 = None;
        let mut got1 = false;
        for (w, &bits) in active.iter().enumerate() {
            let mut bits = bits;
            while bits != 0 {
                let b = (w as u8) * 32 + bits.trailing_zeros() as u8;
                if !got1 {
                    c1 = b;
                    got1 = true;
                } else {
                    c2 = Some(b);
                }
                bits &= bits - 1;
            }
        }
        return match c2 {
            None => scan_utf8_any(hay, Some(c1)),
            Some(c2) => scan_utf8_any2(hay, c1, c2),
        };
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::scan_utf8_set(hay, stop) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= ssse3::BLOCK {
        let level = x86::level();
        if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
            return unsafe { avx512::scan_utf8_set(hay, stop) };
        }
        if level >= x86::AVX2 && hay.len() >= avx2::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
            return unsafe { avx2::scan_utf8_set(hay, stop) };
        }
        if level >= x86::SSSE3 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            return unsafe { ssse3::scan_utf8_set(hay, stop) };
        }
    }
    let _ = (hay, stop);
    (0, 0)
}

/// Scans a prefix of `hay` that is structurally clean UTF-8 containing neither `c1` nor `c2`
/// (both non-continuation bytes), returning `(bytes_consumed, char_count)`.
#[inline(never)]
fn scan_utf8_any2(hay: &[u8], c1: u8, c2: u8) -> (usize, usize) {
    debug_assert!(c1 & 0xc0 != 0x80 && c2 & 0xc0 != 0x80);
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon",
        not(miri)
    ))]
    if hay.len() >= neon::BLOCK {
        #[allow(unsafe_code)]
        // SAFETY: the target has NEON.
        return unsafe { neon::scan_utf8_any2(hay, c1, c2) };
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
    if hay.len() >= sse2::BLOCK {
        if hay.len() >= avx2::BLOCK {
            let level = x86::level();
            if level >= x86::AVX512VBMI && hay.len() >= avx512::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX-512 F/BW/VL/VBMI and POPCNT, and the system saves ZMM registers.
                return unsafe { avx512::scan_utf8_any2(hay, c1, c2) };
            }
            if level >= x86::AVX2 {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
                return unsafe { avx2::scan_utf8_any2(hay, c1, c2) };
            }
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::scan_utf8_any2(hay, c1, c2) };
    }
    let _ = (hay, c1, c2);
    (0, 0)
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
        if places >= avx2::BLOCK && x86::level() >= x86::AVX2 {
            #[allow(unsafe_code)]
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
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
            // SAFETY: the processor has AVX2, POPCNT, and BMI1, and the system saves its registers.
            return unsafe { avx2::rfind_two(a, b, at_a, at_b, is_at) };
        }
        #[allow(unsafe_code)]
        // SAFETY: the target has SSE2.
        return unsafe { sse2::rfind_two(a, b, at_a, at_b, is_at) };
    }
    rfind_two_by_words(a, b, at_a, at_b, is_at)
}

/// `a == b` for two slices of the same length, without a call for the few bytes that this mostly
/// is.
#[inline(always)]
pub(crate) fn eq_same_len(a: &[u8], b: &[u8]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    let n = a.len();
    match (
        a.first_chunk::<8>(),
        b.first_chunk::<8>(),
        a.last_chunk::<8>(),
        b.last_chunk::<8>(),
    ) {
        (Some(a0), Some(b0), Some(a1), Some(b1)) => {
            u64::from_ne_bytes(*a0) == u64::from_ne_bytes(*b0)
                && u64::from_ne_bytes(*a1) == u64::from_ne_bytes(*b1)
                && (n <= 16 || a == b)
        }
        _ => match (
            a.first_chunk::<4>(),
            b.first_chunk::<4>(),
            a.last_chunk::<4>(),
            b.last_chunk::<4>(),
        ) {
            (Some(a0), Some(b0), Some(a1), Some(b1)) => {
                (u32::from_ne_bytes(*a0) ^ u32::from_ne_bytes(*b0))
                    | (u32::from_ne_bytes(*a1) ^ u32::from_ne_bytes(*b1))
                    == 0
            }
            // 0 to 3: the first, the middle and the last one are all of them
            _ => n == 0 || (a[0] ^ b[0]) | (a[n / 2] ^ b[n / 2]) | (a[n - 1] ^ b[n - 1]) == 0,
        },
    }
}

/// `hay.starts_with(target)`, without a call for the few bytes that this mostly is.
#[inline(always)]
pub(crate) fn starts_with(hay: &[u8], target: &[u8]) -> bool {
    hay.get(..target.len())
        .is_some_and(|h| eq_same_len(h, target))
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
macro_rules! finders_rest {
    ($feature:literal) => {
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
use finders_rest;

/// `rfind_two` of the modules below, for blocks of `BLOCK` bytes. The last argument gives a bit for
/// each place of a block, set where both bytes are.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
macro_rules! rfind_two_with {
    ($feature:literal, $splat:ident, |$x:ident, $y:ident, $a:ident, $b:ident| $both:expr) => {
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
use rfind_two_with;

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon",
    not(miri)
))]
#[allow(unsafe_code)]
mod neon;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod x86;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod sse2;

/// For what is too short for AVX2, and for processors without it.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod ssse3;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod avx2;

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[allow(unsafe_code)]
mod avx512;

#[cfg(test)]
mod tests;

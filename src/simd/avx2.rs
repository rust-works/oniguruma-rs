use super::BitSet;
use core::arch::x86_64::*;

pub(super) const BLOCK: usize = 32;

#[inline]
#[target_feature(enable = "avx2,popcnt,bmi1")]
fn load(b: &[u8; BLOCK]) -> __m256i {
    // SAFETY: `b` is 32 readable bytes, and the load needs no alignment.
    unsafe { _mm256_loadu_si256(b.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx2,popcnt,bmi1")]
fn sum_bytes(acc: __m256i) -> usize {
    let sad = _mm256_sad_epu8(acc, _mm256_setzero_si256());
    let lo = _mm256_castsi256_si128(sad);
    let hi = _mm256_extracti128_si256::<1>(sad);
    let sum128 = _mm_add_epi64(lo, hi);
    let sum64 = _mm_add_epi64(sum128, _mm_unpackhi_epi64(sum128, sum128));
    _mm_cvtsi128_si32(sum64) as u32 as usize
}

/// As `find_two_by_words`; the slices are not shorter than a block.
#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find_two(
    a: u8,
    b: u8,
    at_a: &[u8],
    at_b: &[u8],
    is_at: impl Fn(usize) -> bool,
) -> Option<usize> {
    let (a, b) = (_mm256_set1_epi8(a as i8), _mm256_set1_epi8(b as i8));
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
    let m0 = _mm256_movemask_epi8(_mm256_and_si256(
        _mm256_cmpeq_epi8(load(at_a.first_chunk()?), a),
        _mm256_cmpeq_epi8(load(at_b.first_chunk()?), b),
    )) as u32;
    if m0 != 0 {
        if let Some(found) = look(0, m0) {
            return Some(found);
        }
    }
    let (all_a, _) = at_a[BLOCK..].as_chunks::<BLOCK>();
    let (all_b, _) = at_b[BLOCK..].as_chunks::<BLOCK>();
    let (quads_a, tail_a) = all_a.as_chunks::<4>();
    let (quads_b, tail_b) = all_b.as_chunks::<4>();
    let mut off = BLOCK;
    for ([x0, x1, x2, x3], [y0, y1, y2, y3]) in quads_a.iter().zip(quads_b) {
        let e0 = _mm256_and_si256(
            _mm256_cmpeq_epi8(load(x0), a),
            _mm256_cmpeq_epi8(load(y0), b),
        );
        let e1 = _mm256_and_si256(
            _mm256_cmpeq_epi8(load(x1), a),
            _mm256_cmpeq_epi8(load(y1), b),
        );
        let e2 = _mm256_and_si256(
            _mm256_cmpeq_epi8(load(x2), a),
            _mm256_cmpeq_epi8(load(y2), b),
        );
        let e3 = _mm256_and_si256(
            _mm256_cmpeq_epi8(load(x3), a),
            _mm256_cmpeq_epi8(load(y3), b),
        );
        let any = _mm256_or_si256(_mm256_or_si256(e0, e1), _mm256_or_si256(e2, e3));
        if _mm256_movemask_epi8(any) != 0 {
            for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                let m = _mm256_movemask_epi8(e) as u32;
                if m != 0 {
                    if let Some(found) = look(off + k * BLOCK, m) {
                        return Some(found);
                    }
                }
            }
        }
        off += 4 * BLOCK;
    }
    for (x, y) in tail_a.iter().zip(tail_b) {
        let m = _mm256_movemask_epi8(_mm256_and_si256(
            _mm256_cmpeq_epi8(load(x), a),
            _mm256_cmpeq_epi8(load(y), b),
        )) as u32;
        if m != 0 {
            if let Some(found) = look(off, m) {
                return Some(found);
            }
        }
        off += BLOCK;
    }
    if off < at_a.len() {
        return look(
            at_a.len() - BLOCK,
            _mm256_movemask_epi8(_mm256_and_si256(
                _mm256_cmpeq_epi8(load(at_a.last_chunk()?), a),
                _mm256_cmpeq_epi8(load(at_b.last_chunk()?), b),
            )) as u32,
        );
    }
    None
}

super::rfind_two_with!("avx2,popcnt,bmi1", _mm256_set1_epi8, |x, y, a, b| {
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
    #[target_feature(enable = "avx2,popcnt,bmi1")]
    fn new(set: &BitSet) -> Self {
        let w = set.map(|w| w as i32);
        Self {
            ascii: _mm256_broadcastsi128_si256(_mm_setr_epi32(w[0], w[1], w[2], w[3])),
            other: _mm256_broadcastsi128_si256(_mm_setr_epi32(w[4], w[5], w[6], w[7])),
        }
    }

    /// All bits of each byte that is in the set.
    #[inline]
    #[target_feature(enable = "avx2,popcnt,bmi1")]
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
#[target_feature(enable = "avx2,popcnt,bmi1")]
fn pair(a: __m256i, b: __m256i, v: __m256i) -> __m256i {
    _mm256_and_si256(a, _mm256_or_si256(b, v))
}

#[inline]
#[target_feature(enable = "avx2,popcnt,bmi1")]
fn mask(m: __m256i) -> u32 {
    _mm256_movemask_epi8(m) as u32
}

/// `hay` is not shorter than a block.
#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
    macro_rules! scan {
        ($members:expr) => {{
            let members = $members;
            let m0 = mask(members(load(hay.first_chunk()?)));
            if m0 != 0 {
                return Some(m0.trailing_zeros() as usize / PER_BYTE);
            }
            let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
            let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
            let mut off = BLOCK;
            for [b0, b1, b2, b3] in quads {
                let e0 = members(load(b0));
                let e1 = members(load(b1));
                let e2 = members(load(b2));
                let e3 = members(load(b3));
                let any = _mm256_or_si256(_mm256_or_si256(e0, e1), _mm256_or_si256(e2, e3));
                if _mm256_movemask_epi8(any) != 0 {
                    for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                        let m = mask(e);
                        if m != 0 {
                            return Some(off + k * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                        }
                    }
                }
                off += 4 * BLOCK;
            }
            for b in tail_blocks {
                let m = mask(members(load(b)));
                if m != 0 {
                    return Some(off + m.trailing_zeros() as usize / PER_BYTE);
                }
                off += BLOCK;
            }
            if off < hay.len() {
                let m = mask(members(load(hay.last_chunk()?)));
                if m != 0 {
                    return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            None
        }};
    }

    if set[4..8] == [0; 4] {
        let w = [set[0] as i32, set[1] as i32, set[2] as i32, set[3] as i32];
        let ascii = _mm256_broadcastsi128_si256(_mm_setr_epi32(w[0], w[1], w[2], w[3]));
        let bits = _mm256_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low, top) = (
            _mm256_set1_epi8(15),
            _mm256_set1_epi8(7),
            _mm256_set1_epi8(-128),
        );
        scan!(|v: __m256i| {
            let row = _mm256_or_si256(
                _mm256_and_si256(_mm256_srli_epi16::<3>(v), row_mask),
                _mm256_and_si256(v, top),
            );
            let row = _mm256_shuffle_epi8(ascii, row);
            let bit = _mm256_shuffle_epi8(bits, _mm256_and_si256(v, low));
            _mm256_cmpeq_epi8(_mm256_and_si256(row, bit), bit)
        })
    } else if set[4..8] == [!0; 4] {
        let w = [set[0] as i32, set[1] as i32, set[2] as i32, set[3] as i32];
        let ascii = _mm256_broadcastsi128_si256(_mm_setr_epi32(w[0], w[1], w[2], w[3]));
        let bits = _mm256_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low) = (_mm256_set1_epi8(15), _mm256_set1_epi8(7));
        scan!(|v: __m256i| {
            let row =
                _mm256_shuffle_epi8(ascii, _mm256_and_si256(_mm256_srli_epi16::<3>(v), row_mask));
            let bit = _mm256_shuffle_epi8(bits, _mm256_and_si256(v, low));
            let eq = _mm256_cmpeq_epi8(_mm256_and_si256(row, bit), bit);
            _mm256_or_si256(eq, v)
        })
    } else {
        let set = Set::new(set);
        scan!(|v: __m256i| set.members(v))
    }
}

super::finders_rest!("avx2,popcnt,bmi1");

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find_byte(c: u8, hay: &[u8]) -> Option<usize> {
    let target = _mm256_set1_epi8(c as i8);
    let m0 = _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(hay.first_chunk()?), target)) as u32;
    if m0 != 0 {
        return Some(m0.trailing_zeros() as usize);
    }
    let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
    let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
    let mut off = BLOCK;
    for [b0, b1, b2, b3] in quads {
        let e0 = _mm256_cmpeq_epi8(load(b0), target);
        let e1 = _mm256_cmpeq_epi8(load(b1), target);
        let e2 = _mm256_cmpeq_epi8(load(b2), target);
        let e3 = _mm256_cmpeq_epi8(load(b3), target);
        let any = _mm256_or_si256(_mm256_or_si256(e0, e1), _mm256_or_si256(e2, e3));
        if _mm256_movemask_epi8(any) != 0 {
            for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                let m = _mm256_movemask_epi8(e) as u32;
                if m != 0 {
                    return Some(off + k * BLOCK + m.trailing_zeros() as usize);
                }
            }
        }
        off += 4 * BLOCK;
    }
    for b in tail_blocks {
        let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32;
        if m != 0 {
            return Some(off + m.trailing_zeros() as usize);
        }
        off += BLOCK;
    }
    if off < hay.len() {
        let m = _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(hay.last_chunk()?), target)) as u32;
        if m != 0 {
            return Some(hay.len() - BLOCK + m.trailing_zeros() as usize);
        }
    }
    None
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find_not_byte(c: u8, hay: &[u8]) -> Option<usize> {
    let target = _mm256_set1_epi8(c as i8);
    let m0 = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(load(hay.first_chunk()?), target)) as u32);
    if m0 != 0 {
        return Some(m0.trailing_zeros() as usize);
    }
    let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
    let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
    let mut off = BLOCK;
    for [b0, b1, b2, b3] in quads {
        let e0 = _mm256_cmpeq_epi8(load(b0), target);
        let e1 = _mm256_cmpeq_epi8(load(b1), target);
        let e2 = _mm256_cmpeq_epi8(load(b2), target);
        let e3 = _mm256_cmpeq_epi8(load(b3), target);
        let all = _mm256_and_si256(_mm256_and_si256(e0, e1), _mm256_and_si256(e2, e3));
        if _mm256_movemask_epi8(all) != -1 {
            for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                let m = !(_mm256_movemask_epi8(e) as u32);
                if m != 0 {
                    return Some(off + k * BLOCK + m.trailing_zeros() as usize);
                }
            }
        }
        off += 4 * BLOCK;
    }
    for b in tail_blocks {
        let m = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32);
        if m != 0 {
            return Some(off + m.trailing_zeros() as usize);
        }
        off += BLOCK;
    }
    if off < hay.len() {
        let m = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(load(hay.last_chunk()?), target)) as u32);
        if m != 0 {
            return Some(hay.len() - BLOCK + m.trailing_zeros() as usize);
        }
    }
    None
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find_non_ascii_or_bytes(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    macro_rules! scan {
        ($tag:expr) => {{
            let tag = $tag;
            let m0 = _mm256_movemask_epi8(tag(load(hay.first_chunk()?))) as u32;
            if m0 != 0 {
                return Some(m0.trailing_zeros() as usize);
            }
            let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
            let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
            let mut off = BLOCK;
            for [b0, b1, b2, b3] in quads {
                let t0 = tag(load(b0));
                let t1 = tag(load(b1));
                let t2 = tag(load(b2));
                let t3 = tag(load(b3));
                let any = _mm256_or_si256(_mm256_or_si256(t0, t1), _mm256_or_si256(t2, t3));
                if _mm256_movemask_epi8(any) != 0 {
                    for (k, t) in [t0, t1, t2, t3].into_iter().enumerate() {
                        let m = _mm256_movemask_epi8(t) as u32;
                        if m != 0 {
                            return Some(off + k * BLOCK + m.trailing_zeros() as usize);
                        }
                    }
                }
                off += 4 * BLOCK;
            }
            for b in tail_blocks {
                let m = _mm256_movemask_epi8(tag(load(b))) as u32;
                if m != 0 {
                    return Some(off + m.trailing_zeros() as usize);
                }
                off += BLOCK;
            }
            if off < hay.len() {
                let m = _mm256_movemask_epi8(tag(load(hay.last_chunk()?))) as u32;
                if m != 0 {
                    return Some(hay.len() - BLOCK + m.trailing_zeros() as usize);
                }
            }
            None
        }};
    }
    match (c1, c2) {
        (None, _) => scan!(|v: __m256i| v),
        (Some(a), None) => {
            let va = _mm256_set1_epi8(a as i8);
            scan!(|v: __m256i| _mm256_or_si256(v, _mm256_cmpeq_epi8(v, va)))
        }
        (Some(a), Some(c)) => {
            let (va, vc) = (_mm256_set1_epi8(a as i8), _mm256_set1_epi8(c as i8));
            scan!(|v: __m256i| {
                _mm256_or_si256(
                    _mm256_or_si256(v, _mm256_cmpeq_epi8(v, va)),
                    _mm256_cmpeq_epi8(v, vc),
                )
            })
        }
    }
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn rfind_byte(c: u8, hay: &[u8]) -> Option<usize> {
    let target = _mm256_set1_epi8(c as i8);
    let found = |b: &[u8; BLOCK]| _mm256_movemask_epi8(_mm256_cmpeq_epi8(load(b), target)) as u32;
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

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
    let target = _mm256_set1_epi8(c as i8);
    let (blocks, tail) = hay.as_chunks::<BLOCK>();
    let mut off = 0usize;
    let mut total = 0usize;
    let mut last_block = 0usize;
    let mut last_mask = 0u32;

    for group in blocks.chunks(255) {
        let mut acc = _mm256_setzero_si256();
        for b in group {
            let eq = _mm256_cmpeq_epi8(load(b), target);
            acc = _mm256_sub_epi8(acc, eq);
            let m = _mm256_movemask_epi8(eq) as u32;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            off += BLOCK;
        }
        total += sum_bytes(acc);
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

#[target_feature(enable = "avx2,popcnt,bmi1")]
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
    let mut cont = 0usize;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm256_setzero_si256();
        for b in group {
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
                cont += sum_bytes(acc);
                break 'outer;
            }
            acc = _mm256_sub_epi8(acc, is_cont);
            prev_vb = vb;
            off += BLOCK;
        }
        cont += sum_bytes(acc);
    }
    let total = off - cont;
    let start = super::utf8_rollback(hay, off);
    (start, total - usize::from(start < off))
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn scan_utf8_any2(hay: &[u8], c1: u8, c2: u8) -> (usize, usize) {
    let bias = _mm256_set1_epi8(-128);
    let c63 = _mm256_set1_epi8(63);
    let c95 = _mm256_set1_epi8(95);
    let c111 = _mm256_set1_epi8(111);
    let c116 = _mm256_set1_epi8(116);
    let cm64 = _mm256_set1_epi8(-64);
    let s1 = _mm256_set1_epi8(c1 as i8);
    let s2 = _mm256_set1_epi8(c2 as i8);

    let mut prev_vb = bias;
    let mut off = 0usize;
    let mut cont = 0usize;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm256_setzero_si256();
        for b in group {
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
            let stop = _mm256_or_si256(_mm256_cmpeq_epi8(v, s1), _mm256_cmpeq_epi8(v, s2));
            let bad = _mm256_or_si256(_mm256_cmpgt_epi8(vb, c116), stop);
            let err = _mm256_or_si256(bad, _mm256_xor_si256(is_cont, exp));
            if _mm256_movemask_epi8(err) != 0 {
                cont += sum_bytes(acc);
                break 'outer;
            }
            acc = _mm256_sub_epi8(acc, is_cont);
            prev_vb = vb;
            off += BLOCK;
        }
        cont += sum_bytes(acc);
    }
    let total = off - cont;
    let start = super::utf8_rollback(hay, off);
    (start, total - usize::from(start < off))
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn scan_utf8_set(hay: &[u8], stop: &BitSet) -> (usize, usize) {
    let bias = _mm256_set1_epi8(-128);
    let c63 = _mm256_set1_epi8(63);
    let c95 = _mm256_set1_epi8(95);
    let c111 = _mm256_set1_epi8(111);
    let c116 = _mm256_set1_epi8(116);
    let cm64 = _mm256_set1_epi8(-64);
    let set = Set::new(stop);

    let mut prev_vb = bias;
    let mut off = 0usize;
    let mut cont = 0usize;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm256_setzero_si256();
        for b in group {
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
            let in_stop = _mm256_andnot_si256(is_cont, set.members(v));
            let bad = _mm256_or_si256(_mm256_cmpgt_epi8(vb, c116), in_stop);
            let err = _mm256_or_si256(bad, _mm256_xor_si256(is_cont, exp));
            if _mm256_movemask_epi8(err) != 0 {
                cont += sum_bytes(acc);
                break 'outer;
            }
            acc = _mm256_sub_epi8(acc, is_cont);
            prev_vb = vb;
            off += BLOCK;
        }
        cont += sum_bytes(acc);
    }
    let total = off - cont;
    let start = super::utf8_rollback(hay, off);
    (start, total - usize::from(start < off))
}

#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, stop: Option<u8>) -> (usize, usize, Option<usize>) {
    let bias = _mm256_set1_epi8(-128);
    let c63 = _mm256_set1_epi8(63);
    let c95 = _mm256_set1_epi8(95);
    let c111 = _mm256_set1_epi8(111);
    let c116 = _mm256_set1_epi8(116);
    let cm64 = _mm256_set1_epi8(-64);
    let stop_v = _mm256_set1_epi8(stop.unwrap_or(0xff) as i8);
    let target = _mm256_set1_epi8(c as i8);

    let mut prev_vb = bias;
    let mut off = 0usize;
    let mut times = 0usize;
    let mut last_block = 0usize;
    let mut last_mask = 0u32;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm256_setzero_si256();
        for b in group {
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
                times += sum_bytes(acc);
                break 'outer;
            }
            let eq = _mm256_cmpeq_epi8(v, target);
            acc = _mm256_sub_epi8(acc, eq);
            let m = _mm256_movemask_epi8(eq) as u32;
            let has = m != 0;
            last_block = if has { off } else { last_block };
            last_mask = if has { m } else { last_mask };
            prev_vb = vb;
            off += BLOCK;
        }
        times += sum_bytes(acc);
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

#[inline]
#[target_feature(enable = "avx2")]
fn load_mask(m: &[u8; 16]) -> __m256i {
    // SAFETY: `m` is 16 readable bytes, and the load needs no alignment.
    let v = unsafe { _mm_loadu_si128(m.as_ptr().cast()) };
    _mm256_broadcastsi128_si256(v)
}

/// Slim Teddy multi-literal search (`k` in `2..=3`); `places = hay.len() - (k - 1) >= BLOCK`.
#[target_feature(enable = "avx2,popcnt,bmi1")]
pub(super) fn find_teddy(teddy: &super::Teddy, hay: &[u8]) -> Option<usize> {
    let k = teddy.len();
    let places = hay.len().checked_sub(k - 1)?;
    debug_assert!(k == 2 || k == 3);
    debug_assert!(places >= BLOCK);

    let nib = _mm256_set1_epi8(0x0f);
    let zero = _mm256_setzero_si256();
    let lo0 = load_mask(&teddy.lo[0]);
    let hi0 = load_mask(&teddy.hi[0]);
    let lo1 = load_mask(&teddy.lo[1]);
    let hi1 = load_mask(&teddy.hi[1]);
    let s0 = &hay[..places];
    let s1 = &hay[1..1 + places];

    let step = |lo: __m256i, hi: __m256i, b: &[u8; BLOCK]| {
        let v = load(b);
        let lo_idx = _mm256_and_si256(v, nib);
        let hi_idx = _mm256_and_si256(_mm256_srli_epi16::<4>(v), nib);
        _mm256_and_si256(
            _mm256_shuffle_epi8(lo, lo_idx),
            _mm256_shuffle_epi8(hi, hi_idx),
        )
    };
    let first_hit = |cand: __m256i| -> Option<usize> {
        let m = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(cand, zero)) as u32);
        (m != 0).then(|| m.trailing_zeros() as usize)
    };

    if k == 2 {
        let cand2 = |a: &[u8; BLOCK], b: &[u8; BLOCK]| {
            _mm256_and_si256(step(lo0, hi0, a), step(lo1, hi1, b))
        };
        if let Some(at) = first_hit(cand2(s0.first_chunk()?, s1.first_chunk()?)) {
            return Some(at);
        }
        let (all0, _) = s0[BLOCK..].as_chunks::<BLOCK>();
        let (all1, _) = s1[BLOCK..].as_chunks::<BLOCK>();
        let (quads0, tail0) = all0.as_chunks::<4>();
        let (quads1, tail1) = all1.as_chunks::<4>();
        let mut off = BLOCK;
        for ([a0, a1, a2, a3], [b0, b1, b2, b3]) in quads0.iter().zip(quads1) {
            let c0 = cand2(a0, b0);
            let c1 = cand2(a1, b1);
            let c2 = cand2(a2, b2);
            let c3 = cand2(a3, b3);
            let any = _mm256_or_si256(_mm256_or_si256(c0, c1), _mm256_or_si256(c2, c3));
            if _mm256_testz_si256(any, any) == 0 {
                for (j, c) in [c0, c1, c2, c3].into_iter().enumerate() {
                    if let Some(at) = first_hit(c) {
                        return Some(off + j * BLOCK + at);
                    }
                }
            }
            off += 4 * BLOCK;
        }
        for (a, b) in tail0.iter().zip(tail1) {
            if let Some(at) = first_hit(cand2(a, b)) {
                return Some(off + at);
            }
            off += BLOCK;
        }
        if off < places {
            if let Some(at) = first_hit(cand2(s0.last_chunk()?, s1.last_chunk()?)) {
                return Some(places - BLOCK + at);
            }
        }
        None
    } else {
        let lo2 = load_mask(&teddy.lo[2]);
        let hi2 = load_mask(&teddy.hi[2]);
        let s2 = &hay[2..2 + places];
        let cand3 = |a: &[u8; BLOCK], b: &[u8; BLOCK], c: &[u8; BLOCK]| {
            _mm256_and_si256(
                _mm256_and_si256(step(lo0, hi0, a), step(lo1, hi1, b)),
                step(lo2, hi2, c),
            )
        };
        if let Some(at) = first_hit(cand3(
            s0.first_chunk()?,
            s1.first_chunk()?,
            s2.first_chunk()?,
        )) {
            return Some(at);
        }
        let (all0, _) = s0[BLOCK..].as_chunks::<BLOCK>();
        let (all1, _) = s1[BLOCK..].as_chunks::<BLOCK>();
        let (all2, _) = s2[BLOCK..].as_chunks::<BLOCK>();
        let (quads0, tail0) = all0.as_chunks::<4>();
        let (quads1, tail1) = all1.as_chunks::<4>();
        let (quads2, tail2) = all2.as_chunks::<4>();
        let mut off = BLOCK;
        for (([a0, a1, a2, a3], [b0, b1, b2, b3]), [d0, d1, d2, d3]) in
            quads0.iter().zip(quads1).zip(quads2)
        {
            let c0 = cand3(a0, b0, d0);
            let c1 = cand3(a1, b1, d1);
            let c2 = cand3(a2, b2, d2);
            let c3 = cand3(a3, b3, d3);
            let any = _mm256_or_si256(_mm256_or_si256(c0, c1), _mm256_or_si256(c2, c3));
            if _mm256_testz_si256(any, any) == 0 {
                for (j, c) in [c0, c1, c2, c3].into_iter().enumerate() {
                    if let Some(at) = first_hit(c) {
                        return Some(off + j * BLOCK + at);
                    }
                }
            }
            off += 4 * BLOCK;
        }
        for ((a, b), d) in tail0.iter().zip(tail1).zip(tail2) {
            if let Some(at) = first_hit(cand3(a, b, d)) {
                return Some(off + at);
            }
            off += BLOCK;
        }
        if off < places {
            if let Some(at) = first_hit(cand3(s0.last_chunk()?, s1.last_chunk()?, s2.last_chunk()?))
            {
                return Some(places - BLOCK + at);
            }
        }
        None
    }
}

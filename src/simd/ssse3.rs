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

#[inline]
#[target_feature(enable = "ssse3")]
fn sum_bytes(acc: __m128i) -> usize {
    let sad = _mm_sad_epu8(acc, _mm_setzero_si128());
    let hi = _mm_unpackhi_epi64(sad, sad);
    let sum = _mm_add_epi64(sad, hi);
    _mm_cvtsi128_si32(sum) as u32 as usize
}

/// `hay` is not shorter than a block.
#[target_feature(enable = "ssse3")]
pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
    macro_rules! scan {
        ($members:expr) => {{
            let members = $members;
            let (blocks, _) = hay.as_chunks::<BLOCK>();
            for (i, b) in blocks.iter().enumerate() {
                let m = members(b);
                if m != 0 {
                    return Some(i * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            if blocks.len() * BLOCK < hay.len() {
                let m = members(hay.last_chunk()?);
                if m != 0 {
                    return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            None
        }};
    }

    if set[4..8] == [0; 4] {
        let w = [set[0] as i32, set[1] as i32, set[2] as i32, set[3] as i32];
        let ascii = _mm_setr_epi32(w[0], w[1], w[2], w[3]);
        let bits = _mm_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low, top) = (_mm_set1_epi8(15), _mm_set1_epi8(7), _mm_set1_epi8(-128));
        scan!(|b: &[u8; BLOCK]| {
            let v = load(b);
            let row = _mm_or_si128(
                _mm_and_si128(_mm_srli_epi16::<3>(v), row_mask),
                _mm_and_si128(v, top),
            );
            let row = _mm_shuffle_epi8(ascii, row);
            let bit = _mm_shuffle_epi8(bits, _mm_and_si128(v, low));
            mask(_mm_cmpeq_epi8(_mm_and_si128(row, bit), bit))
        })
    } else if set[4..8] == [!0; 4] {
        let w = [set[0] as i32, set[1] as i32, set[2] as i32, set[3] as i32];
        let ascii = _mm_setr_epi32(w[0], w[1], w[2], w[3]);
        let bits = _mm_set1_epi64x(0x8040_2010_0804_0201_u64 as i64);
        let (row_mask, low) = (_mm_set1_epi8(15), _mm_set1_epi8(7));
        scan!(|b: &[u8; BLOCK]| {
            let v = load(b);
            let row = _mm_shuffle_epi8(ascii, _mm_and_si128(_mm_srli_epi16::<3>(v), row_mask));
            let bit = _mm_shuffle_epi8(bits, _mm_and_si128(v, low));
            let eq = _mm_cmpeq_epi8(_mm_and_si128(row, bit), bit);
            mask(_mm_or_si128(eq, v))
        })
    } else {
        let set = Set::new(set);
        scan!(|b: &[u8; BLOCK]| mask(set.members(load(b))))
    }
}

super::finders_rest!("ssse3");

#[target_feature(enable = "ssse3")]
pub(super) fn scan_utf8_set(hay: &[u8], stop: &BitSet) -> (usize, usize) {
    let bias = _mm_set1_epi8(-128);
    let c63 = _mm_set1_epi8(63);
    let c95 = _mm_set1_epi8(95);
    let c111 = _mm_set1_epi8(111);
    let c116 = _mm_set1_epi8(116);
    let cm64 = _mm_set1_epi8(-64);
    let set = Set::new(stop);

    let mut prev_vb = bias;
    let mut off = 0usize;
    let mut cont = 0usize;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm_setzero_si128();
        for b in group {
            let v = load(b);
            let vb = _mm_xor_si128(v, bias);
            let is_cont = _mm_cmpgt_epi8(cm64, v);
            let vb1 = _mm_alignr_epi8::<15>(vb, prev_vb);
            let vb2 = _mm_alignr_epi8::<14>(vb, prev_vb);
            let vb3 = _mm_alignr_epi8::<13>(vb, prev_vb);
            let exp = _mm_or_si128(
                _mm_or_si128(_mm_cmpgt_epi8(vb1, c63), _mm_cmpgt_epi8(vb2, c95)),
                _mm_cmpgt_epi8(vb3, c111),
            );
            let in_stop = _mm_andnot_si128(is_cont, set.members(v));
            let bad = _mm_or_si128(_mm_cmpgt_epi8(vb, c116), in_stop);
            let err = _mm_or_si128(bad, _mm_xor_si128(is_cont, exp));
            if _mm_movemask_epi8(err) != 0 {
                cont += sum_bytes(acc);
                break 'outer;
            }
            acc = _mm_sub_epi8(acc, is_cont);
            prev_vb = vb;
            off += BLOCK;
        }
        cont += sum_bytes(acc);
    }
    let total = off - cont;
    let start = super::utf8_rollback(hay, off);
    (start, total - usize::from(start < off))
}

/// Slim Teddy multi-literal search (`k` in `2..=3`); `places = hay.len() - (k - 1) >= BLOCK`.
#[target_feature(enable = "ssse3")]
pub(super) fn find_teddy(teddy: &super::Teddy, hay: &[u8]) -> Option<usize> {
    let k = teddy.len();
    let places = hay.len().checked_sub(k - 1)?;
    debug_assert!(k == 2 || k == 3);
    debug_assert!(places >= BLOCK);

    let nib = _mm_set1_epi8(0x0f);
    let zero = _mm_setzero_si128();
    let lo0 = load(&teddy.lo[0]);
    let hi0 = load(&teddy.hi[0]);
    let lo1 = load(&teddy.lo[1]);
    let hi1 = load(&teddy.hi[1]);
    let s0 = &hay[..places];
    let s1 = &hay[1..1 + places];

    let step = |lo: __m128i, hi: __m128i, b: &[u8; BLOCK]| {
        let v = load(b);
        let lo_idx = _mm_and_si128(v, nib);
        let hi_idx = _mm_and_si128(_mm_srli_epi16::<4>(v), nib);
        _mm_and_si128(_mm_shuffle_epi8(lo, lo_idx), _mm_shuffle_epi8(hi, hi_idx))
    };
    let first_hit = |cand: __m128i| -> Option<usize> {
        let m = (_mm_movemask_epi8(_mm_cmpeq_epi8(cand, zero)) as u32) ^ 0xffff;
        (m != 0).then(|| m.trailing_zeros() as usize)
    };

    if k == 2 {
        let cand2 =
            |a: &[u8; BLOCK], b: &[u8; BLOCK]| _mm_and_si128(step(lo0, hi0, a), step(lo1, hi1, b));
        let (blocks0, _) = s0.as_chunks::<BLOCK>();
        let (blocks1, _) = s1.as_chunks::<BLOCK>();
        for (i, (a, b)) in blocks0.iter().zip(blocks1).enumerate() {
            if let Some(at) = first_hit(cand2(a, b)) {
                return Some(i * BLOCK + at);
            }
        }
        if blocks0.len() * BLOCK < places {
            if let Some(at) = first_hit(cand2(s0.last_chunk()?, s1.last_chunk()?)) {
                return Some(places - BLOCK + at);
            }
        }
        None
    } else {
        let lo2 = load(&teddy.lo[2]);
        let hi2 = load(&teddy.hi[2]);
        let s2 = &hay[2..2 + places];
        let cand3 = |a: &[u8; BLOCK], b: &[u8; BLOCK], c: &[u8; BLOCK]| {
            _mm_and_si128(
                _mm_and_si128(step(lo0, hi0, a), step(lo1, hi1, b)),
                step(lo2, hi2, c),
            )
        };
        let (blocks0, _) = s0.as_chunks::<BLOCK>();
        let (blocks1, _) = s1.as_chunks::<BLOCK>();
        let (blocks2, _) = s2.as_chunks::<BLOCK>();
        for (i, ((a, b), c)) in blocks0.iter().zip(blocks1).zip(blocks2).enumerate() {
            if let Some(at) = first_hit(cand3(a, b, c)) {
                return Some(i * BLOCK + at);
            }
        }
        if blocks0.len() * BLOCK < places {
            if let Some(at) = first_hit(cand3(s0.last_chunk()?, s1.last_chunk()?, s2.last_chunk()?))
            {
                return Some(places - BLOCK + at);
            }
        }
        None
    }
}

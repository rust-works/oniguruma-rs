use super::BitSet;
use core::arch::x86_64::*;

pub(super) const BLOCK: usize = 64;
const PER_BYTE: usize = 1;

#[inline]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
fn load(b: &[u8; BLOCK]) -> __m512i {
    // SAFETY: `b` is 64 readable bytes, and the load needs no alignment.
    unsafe { _mm512_loadu_si512(b.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
fn splat(c: u8) -> __m512i {
    _mm512_set1_epi8(c as i8)
}

/// 256-bit set duplicated in both halves of a 64-byte register so `vpermb`'s 6-bit index wraps
/// bit 5 from `_mm512_srli_epi16::<3>` into the identical upper half without an explicit mask.
struct Set(__m512i);

impl Set {
    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
    fn new(set: &BitSet) -> Self {
        let w = set.map(|w| w as i32);
        Self(_mm512_broadcast_i64x4(_mm256_setr_epi32(
            w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7],
        )))
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
    fn members_mask(&self, v: __m512i) -> u64 {
        let bits = _mm512_set1_epi64(0x8040_2010_0804_0201_u64 as i64);
        let row = _mm512_permutexvar_epi8(_mm512_srli_epi16::<3>(v), self.0);
        _mm512_test_epi8_mask(row, _mm512_permutexvar_epi8(v, bits))
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
    fn members(&self, v: __m512i) -> u64 {
        self.members_mask(v)
    }
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
fn pair(a: u64, b: u64, v: __m512i) -> u64 {
    a & (b | _mm512_movepi8_mask(v))
}

#[inline]
const fn mask(m: u64) -> u64 {
    m
}

/// `hay` is not shorter than a block.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn find(set: &BitSet, hay: &[u8]) -> Option<usize> {
    let set = Set::new(set);
    let m0 = set.members_mask(load(hay.first_chunk()?));
    if m0 != 0 {
        return Some(m0.trailing_zeros() as usize);
    }
    let (quads, tail) = hay[BLOCK..].as_chunks::<BLOCK>().0.as_chunks::<4>();
    let mut off = BLOCK;
    for [b0, b1, b2, b3] in quads {
        let ms = [
            set.members_mask(load(b0)),
            set.members_mask(load(b1)),
            set.members_mask(load(b2)),
            set.members_mask(load(b3)),
        ];
        if (ms[0] | ms[1] | ms[2] | ms[3]) != 0 {
            for (k, m) in ms.into_iter().enumerate() {
                if m != 0 {
                    return Some(off + k * BLOCK + m.trailing_zeros() as usize);
                }
            }
        }
        off += 4 * BLOCK;
    }
    for b in tail {
        let m = set.members_mask(load(b));
        if m != 0 {
            return Some(off + m.trailing_zeros() as usize);
        }
        off += BLOCK;
    }
    if off < hay.len() {
        let m = set.members_mask(load(hay.last_chunk()?));
        if m != 0 {
            return Some(hay.len() - BLOCK + m.trailing_zeros() as usize);
        }
    }
    None
}

super::finders_rest!("avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1");

#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn count_and_last_byte(c: u8, hay: &[u8]) -> (usize, Option<usize>) {
    let target = splat(c);
    let (blocks, tail) = hay.as_chunks::<BLOCK>();
    let (mut off, mut total, mut last_block, mut last_mask) = (0usize, 0usize, 0usize, 0u64);
    for b in blocks {
        let m = _mm512_cmpeq_epi8_mask(load(b), target);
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

macro_rules! scan_utf8 {
    ($hay:expr, $stop:expr) => {{
        let mut cont = 0usize;
        let off = scan_utf8!($hay, $stop, |_, c: u64, _| cont += c.count_ones() as usize);
        let start = super::utf8_rollback($hay, off);
        (start, (off - cont) - usize::from(start < off))
    }};
    ($hay:expr, $stop:expr, $on_ok:expr) => {{
        let (stop, mut on_ok) = ($stop, $on_ok);
        let (c_bf, c_df, c_ef) = (splat(0xbf), splat(0xdf), splat(0xef));
        let (c_f4, cm64) = (splat(0xf4), splat(0xc0));
        let (mut carry, mut off) = (0u64, 0usize);
        for b in $hay.as_chunks::<BLOCK>().0 {
            let v = load(b);
            let is_cont = _mm512_cmpgt_epi8_mask(cm64, v);
            let ge_c0 = _mm512_cmpgt_epu8_mask(v, c_bf);
            let ge_e0 = _mm512_cmpgt_epu8_mask(v, c_df);
            let ge_f0 = _mm512_cmpgt_epu8_mask(v, c_ef);
            let exp = carry | (ge_c0 << 1) | (ge_e0 << 2) | (ge_f0 << 3);
            if (_mm512_cmpgt_epu8_mask(v, c_f4) | stop(v, is_cont) | (is_cont ^ exp)) != 0 {
                break;
            }
            on_ok(v, is_cont, off);
            carry = (ge_c0 >> 63) | (ge_e0 >> 62) | (ge_f0 >> 61);
            off += BLOCK;
        }
        off
    }};
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn scan_utf8_any(hay: &[u8], stop: Option<u8>) -> (usize, usize) {
    let stop_v = splat(stop.unwrap_or(0xff));
    scan_utf8!(hay, |v, _| _mm512_cmpeq_epi8_mask(v, stop_v))
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn scan_utf8_any2(hay: &[u8], c1: u8, c2: u8) -> (usize, usize) {
    let (s1, s2) = (splat(c1), splat(c2));
    scan_utf8!(hay, |v, _| _mm512_cmpeq_epi8_mask(v, s1)
        | _mm512_cmpeq_epi8_mask(v, s2))
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn scan_utf8_set(hay: &[u8], stop: &BitSet) -> (usize, usize) {
    let set = Set::new(stop);
    scan_utf8!(hay, |v, is_cont: u64| set.members_mask(v) & !is_cont)
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi,popcnt,bmi1")]
pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, stop: Option<u8>) -> (usize, usize, Option<usize>) {
    let (stop_v, target) = (splat(stop.unwrap_or(0xff)), splat(c));
    let (mut times, mut last_block, mut last_mask) = (0usize, 0usize, 0u64);
    let on_ok = |v, _, off| {
        let eq = _mm512_cmpeq_epi8_mask(v, target);
        times += eq.count_ones() as usize;
        let has = eq != 0;
        last_block = if has { off } else { last_block };
        last_mask = if has { eq } else { last_mask };
    };
    let off = scan_utf8!(hay, |v, _| _mm512_cmpeq_epi8_mask(v, stop_v), on_ok);
    let start = super::utf8_rollback(hay, off);
    let last = if start < off && hay[start] == c {
        times -= 1;
        (times != 0)
            .then(|| super::rfind_byte(c, &hay[..start]))
            .flatten()
    } else {
        (last_mask != 0).then(|| last_block + last_mask.ilog2() as usize)
    };
    (start, times, last)
}

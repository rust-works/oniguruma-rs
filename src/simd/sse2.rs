use core::arch::x86_64::*;

pub(super) const BLOCK: usize = 16;

#[inline]
#[target_feature(enable = "sse2")]
fn load(b: &[u8; BLOCK]) -> __m128i {
    // SAFETY: `b` is 16 readable bytes, and the load needs no alignment.
    unsafe { _mm_loadu_si128(b.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn sum_bytes(acc: __m128i) -> usize {
    let sad = _mm_sad_epu8(acc, _mm_setzero_si128());
    let hi = _mm_unpackhi_epi64(sad, sad);
    let sum = _mm_add_epi64(sad, hi);
    _mm_cvtsi128_si32(sum) as u32 as usize
}

/// As `find_two_by_words`; the slices are not shorter than a block.
#[target_feature(enable = "sse2")]
pub(super) fn find_two(
    a: u8,
    b: u8,
    at_a: &[u8],
    at_b: &[u8],
    is_at: impl Fn(usize) -> bool,
) -> Option<usize> {
    let (a, b) = (_mm_set1_epi8(a as i8), _mm_set1_epi8(b as i8));
    let both = |x: &[u8; BLOCK], y: &[u8; BLOCK]| {
        _mm_movemask_epi8(_mm_and_si128(
            _mm_cmpeq_epi8(load(x), a),
            _mm_cmpeq_epi8(load(y), b),
        )) as u32
    };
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

super::rfind_two_with!("sse2", _mm_set1_epi8, |x, y, a, b| {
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
pub(super) fn find_not_byte(c: u8, hay: &[u8]) -> Option<usize> {
    let target = _mm_set1_epi8(c as i8);
    let found =
        |b: &[u8; BLOCK]| u32::from(!(_mm_movemask_epi8(_mm_cmpeq_epi8(load(b), target)) as u16));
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
pub(super) fn find_non_ascii_or_bytes(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    macro_rules! scan {
        ($found:expr) => {{
            let found = $found;
            let (blocks, _) = hay.as_chunks::<BLOCK>();
            for (i, b) in blocks.iter().enumerate() {
                let m = found(b);
                if m != 0 {
                    return Some(i * BLOCK + m.trailing_zeros() as usize);
                }
            }
            let m = found(hay.last_chunk()?);
            (m != 0).then(|| hay.len() - BLOCK + m.trailing_zeros() as usize)
        }};
    }
    match (c1, c2) {
        (None, _) => scan!(|b: &[u8; BLOCK]| _mm_movemask_epi8(load(b)) as u32),
        (Some(a), None) => {
            let va = _mm_set1_epi8(a as i8);
            scan!(|b: &[u8; BLOCK]| {
                let v = load(b);
                _mm_movemask_epi8(_mm_or_si128(v, _mm_cmpeq_epi8(v, va))) as u32
            })
        }
        (Some(a), Some(c)) => {
            let (va, vc) = (_mm_set1_epi8(a as i8), _mm_set1_epi8(c as i8));
            scan!(|b: &[u8; BLOCK]| {
                let v = load(b);
                _mm_movemask_epi8(_mm_or_si128(
                    _mm_or_si128(v, _mm_cmpeq_epi8(v, va)),
                    _mm_cmpeq_epi8(v, vc),
                )) as u32
            })
        }
    }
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

    for group in blocks.chunks(255) {
        let mut acc = _mm_setzero_si128();
        for b in group {
            let eq = _mm_cmpeq_epi8(load(b), target);
            acc = _mm_sub_epi8(acc, eq);
            let m = _mm_movemask_epi8(eq) as u32;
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
    let mut cont = 0usize;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm_setzero_si128();
        for b in group {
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

#[target_feature(enable = "sse2")]
pub(super) fn scan_utf8_any2(hay: &[u8], c1: u8, c2: u8) -> (usize, usize) {
    let bias = _mm_set1_epi8(-128);
    let c63 = _mm_set1_epi8(63);
    let c95 = _mm_set1_epi8(95);
    let c111 = _mm_set1_epi8(111);
    let c116 = _mm_set1_epi8(116);
    let cm64 = _mm_set1_epi8(-64);
    let s1 = _mm_set1_epi8(c1 as i8);
    let s2 = _mm_set1_epi8(c2 as i8);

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
            let vb1 = _mm_or_si128(_mm_slli_si128::<1>(vb), _mm_srli_si128::<15>(prev_vb));
            let vb2 = _mm_or_si128(_mm_slli_si128::<2>(vb), _mm_srli_si128::<14>(prev_vb));
            let vb3 = _mm_or_si128(_mm_slli_si128::<3>(vb), _mm_srli_si128::<13>(prev_vb));
            let exp = _mm_or_si128(
                _mm_or_si128(_mm_cmpgt_epi8(vb1, c63), _mm_cmpgt_epi8(vb2, c95)),
                _mm_cmpgt_epi8(vb3, c111),
            );
            let stop = _mm_or_si128(_mm_cmpeq_epi8(v, s1), _mm_cmpeq_epi8(v, s2));
            let bad = _mm_or_si128(_mm_cmpgt_epi8(vb, c116), stop);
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

#[target_feature(enable = "sse2")]
pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, stop: Option<u8>) -> (usize, usize, Option<usize>) {
    let bias = _mm_set1_epi8(-128);
    let c63 = _mm_set1_epi8(63);
    let c95 = _mm_set1_epi8(95);
    let c111 = _mm_set1_epi8(111);
    let c116 = _mm_set1_epi8(116);
    let cm64 = _mm_set1_epi8(-64);
    let stop_v = _mm_set1_epi8(stop.unwrap_or(0xff) as i8);
    let target = _mm_set1_epi8(c as i8);

    let mut prev_vb = bias;
    let mut off = 0usize;
    let mut times = 0usize;
    let mut last_block = 0usize;
    let mut last_mask = 0u32;
    let (blocks, _) = hay.as_chunks::<BLOCK>();

    'outer: for group in blocks.chunks(255) {
        let mut acc = _mm_setzero_si128();
        for b in group {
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
                times += sum_bytes(acc);
                break 'outer;
            }
            let eq = _mm_cmpeq_epi8(v, target);
            acc = _mm_sub_epi8(acc, eq);
            let m = _mm_movemask_epi8(eq) as u32;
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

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

super::finders_rest!("neon");

/// `hay` is not shorter than a block.
#[target_feature(enable = "neon")]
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
                let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));
                if vmaxvq_u8(any) != 0 {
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
        let tbl = vreinterpretq_u8_u32(load_words(&[set[0], set[1], set[2], set[3]]));
        let bits = load(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
        let seven = vdupq_n_u8(7);
        scan!(|v: uint8x16_t| {
            let row = vqtbl1q_u8(tbl, vshrq_n_u8::<3>(v));
            vtstq_u8(row, vqtbl1q_u8(bits, vandq_u8(v, seven)))
        })
    } else if set[4..8] == [!0; 4] {
        let tbl = vreinterpretq_u8_u32(load_words(&[set[0], set[1], set[2], set[3]]));
        let bits = load(&[1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128]);
        let seven = vdupq_n_u8(7);
        let hi = vdupq_n_u8(0x80);
        let tag = |v: uint8x16_t| {
            let row = vqtbl1q_u8(tbl, vshrq_n_u8::<3>(v));
            vorrq_u8(vtstq_u8(row, vqtbl1q_u8(bits, vandq_u8(v, seven))), v)
        };
        let m0 = mask(vcgeq_u8(tag(load(hay.first_chunk()?)), hi));
        if m0 != 0 {
            return Some(m0.trailing_zeros() as usize / PER_BYTE);
        }
        let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
        let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
        let mut off = BLOCK;
        for [b0, b1, b2, b3] in quads {
            let t0 = tag(load(b0));
            let t1 = tag(load(b1));
            let t2 = tag(load(b2));
            let t3 = tag(load(b3));
            let any = vorrq_u8(vorrq_u8(t0, t1), vorrq_u8(t2, t3));
            if vmaxvq_u8(any) >= 0x80 {
                for (k, t) in [t0, t1, t2, t3].into_iter().enumerate() {
                    let m = mask(vcgeq_u8(t, hi));
                    if m != 0 {
                        return Some(off + k * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                    }
                }
            }
            off += 4 * BLOCK;
        }
        for b in tail_blocks {
            let m = mask(vcgeq_u8(tag(load(b)), hi));
            if m != 0 {
                return Some(off + m.trailing_zeros() as usize / PER_BYTE);
            }
            off += BLOCK;
        }
        if off < hay.len() {
            let m = mask(vcgeq_u8(tag(load(hay.last_chunk()?)), hi));
            if m != 0 {
                return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
            }
        }
        None
    } else {
        let set = Set::new(set);
        scan!(|v: uint8x16_t| set.members(v))
    }
}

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
    let m0 = mask(vandq_u8(
        vceqq_u8(load(at_a.first_chunk()?), a),
        vceqq_u8(load(at_b.first_chunk()?), b),
    ));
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
        let e0 = vandq_u8(vceqq_u8(load(x0), a), vceqq_u8(load(y0), b));
        let e1 = vandq_u8(vceqq_u8(load(x1), a), vceqq_u8(load(y1), b));
        let e2 = vandq_u8(vceqq_u8(load(x2), a), vceqq_u8(load(y2), b));
        let e3 = vandq_u8(vceqq_u8(load(x3), a), vceqq_u8(load(y3), b));
        let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));
        if vmaxvq_u8(any) != 0 {
            for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                let m = mask(e);
                if m != 0 {
                    let found = look(off + k * BLOCK, m);
                    if found.is_some() {
                        return found;
                    }
                }
            }
        }
        off += 4 * BLOCK;
    }
    for (x, y) in tail_a.iter().zip(tail_b) {
        let m = mask(vandq_u8(vceqq_u8(load(x), a), vceqq_u8(load(y), b)));
        if m != 0 {
            let found = look(off, m);
            if found.is_some() {
                return found;
            }
        }
        off += BLOCK;
    }
    if off < at_a.len() {
        return look(
            at_a.len() - BLOCK,
            mask(vandq_u8(
                vceqq_u8(load(at_a.last_chunk()?), a),
                vceqq_u8(load(at_b.last_chunk()?), b),
            )),
        );
    }
    None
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
    let m0 = mask(vceqq_u8(load(hay.first_chunk()?), target));
    if m0 != 0 {
        return Some(m0.trailing_zeros() as usize / PER_BYTE);
    }
    let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
    let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
    let mut off = BLOCK;
    for [b0, b1, b2, b3] in quads {
        let e0 = vceqq_u8(load(b0), target);
        let e1 = vceqq_u8(load(b1), target);
        let e2 = vceqq_u8(load(b2), target);
        let e3 = vceqq_u8(load(b3), target);
        let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));
        if vmaxvq_u8(any) != 0 {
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
        let m = mask(vceqq_u8(load(b), target));
        if m != 0 {
            return Some(off + m.trailing_zeros() as usize / PER_BYTE);
        }
        off += BLOCK;
    }
    if off < hay.len() {
        let m = mask(vceqq_u8(load(hay.last_chunk()?), target));
        if m != 0 {
            return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
        }
    }
    None
}

#[target_feature(enable = "neon")]
pub(super) fn find_not_byte(c: u8, hay: &[u8]) -> Option<usize> {
    let target = vdupq_n_u8(c);
    let m0 = mask(vmvnq_u8(vceqq_u8(load(hay.first_chunk()?), target)));
    if m0 != 0 {
        return Some(m0.trailing_zeros() as usize / PER_BYTE);
    }
    let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
    let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
    let mut off = BLOCK;
    for [b0, b1, b2, b3] in quads {
        let e0 = vceqq_u8(load(b0), target);
        let e1 = vceqq_u8(load(b1), target);
        let e2 = vceqq_u8(load(b2), target);
        let e3 = vceqq_u8(load(b3), target);
        let all = vandq_u8(vandq_u8(e0, e1), vandq_u8(e2, e3));
        if vminvq_u8(all) != 0xff {
            for (k, e) in [e0, e1, e2, e3].into_iter().enumerate() {
                let m = mask(vmvnq_u8(e));
                if m != 0 {
                    return Some(off + k * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
        }
        off += 4 * BLOCK;
    }
    for b in tail_blocks {
        let m = mask(vmvnq_u8(vceqq_u8(load(b), target)));
        if m != 0 {
            return Some(off + m.trailing_zeros() as usize / PER_BYTE);
        }
        off += BLOCK;
    }
    if off < hay.len() {
        let m = mask(vmvnq_u8(vceqq_u8(load(hay.last_chunk()?), target)));
        if m != 0 {
            return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
        }
    }
    None
}

#[target_feature(enable = "neon")]
pub(super) fn find_non_ascii_or_bytes(c1: Option<u8>, c2: Option<u8>, hay: &[u8]) -> Option<usize> {
    let hi = vdupq_n_u8(0x80);
    macro_rules! scan {
        ($tag:expr) => {{
            let tag = $tag;
            let m0 = mask(vcgeq_u8(tag(load(hay.first_chunk()?)), hi));
            if m0 != 0 {
                return Some(m0.trailing_zeros() as usize / PER_BYTE);
            }
            let (all_blocks, _) = hay[BLOCK..].as_chunks::<BLOCK>();
            let (quads, tail_blocks) = all_blocks.as_chunks::<4>();
            let mut off = BLOCK;
            for [b0, b1, b2, b3] in quads {
                let t0 = tag(load(b0));
                let t1 = tag(load(b1));
                let t2 = tag(load(b2));
                let t3 = tag(load(b3));
                let any = vorrq_u8(vorrq_u8(t0, t1), vorrq_u8(t2, t3));
                if vmaxvq_u8(any) >= 0x80 {
                    for (k, t) in [t0, t1, t2, t3].into_iter().enumerate() {
                        let m = mask(vcgeq_u8(t, hi));
                        if m != 0 {
                            return Some(off + k * BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                        }
                    }
                }
                off += 4 * BLOCK;
            }
            for b in tail_blocks {
                let m = mask(vcgeq_u8(tag(load(b)), hi));
                if m != 0 {
                    return Some(off + m.trailing_zeros() as usize / PER_BYTE);
                }
                off += BLOCK;
            }
            if off < hay.len() {
                let m = mask(vcgeq_u8(tag(load(hay.last_chunk()?)), hi));
                if m != 0 {
                    return Some(hay.len() - BLOCK + m.trailing_zeros() as usize / PER_BYTE);
                }
            }
            None
        }};
    }
    match (c1, c2) {
        (None, _) => scan!(|v| v),
        (Some(a), None) => {
            let va = vdupq_n_u8(a);
            scan!(|v| vorrq_u8(v, vceqq_u8(v, va)))
        }
        (Some(a), Some(b)) => {
            let (va, vb) = (vdupq_n_u8(a), vdupq_n_u8(b));
            scan!(|v| vorrq_u8(vorrq_u8(v, vceqq_u8(v, va)), vceqq_u8(v, vb)))
        }
    }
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
pub(super) fn scan_utf8_any2(hay: &[u8], c1: u8, c2: u8) -> (usize, usize) {
    let c_c0 = vdupq_n_u8(0xc0);
    let c_e0 = vdupq_n_u8(0xe0);
    let c_f0 = vdupq_n_u8(0xf0);
    let c_f5 = vdupq_n_u8(0xf5);
    let c_m64 = vdupq_n_s8(-64);
    let s1 = vdupq_n_u8(c1);
    let s2 = vdupq_n_u8(c2);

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
            let stop = vorrq_u8(vceqq_u8(v, s1), vceqq_u8(v, s2));
            let bad = vorrq_u8(vcgeq_u8(v, c_f5), stop);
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
pub(super) fn scan_utf8_set(hay: &[u8], stop: &BitSet) -> (usize, usize) {
    let c_c0 = vdupq_n_u8(0xc0);
    let c_e0 = vdupq_n_u8(0xe0);
    let c_f0 = vdupq_n_u8(0xf0);
    let c_f5 = vdupq_n_u8(0xf5);
    let c_m64 = vdupq_n_s8(-64);
    let set = Set::new(stop);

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
            let in_stop = vbicq_u8(set.members(v), is_cont);
            let bad = vorrq_u8(vcgeq_u8(v, c_f5), in_stop);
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
pub(super) fn scan_utf8_peek(hay: &[u8], c: u8, stop: Option<u8>) -> (usize, usize, Option<usize>) {
    let c_c0 = vdupq_n_u8(0xc0);
    let c_e0 = vdupq_n_u8(0xe0);
    let c_f0 = vdupq_n_u8(0xf0);
    let c_f5 = vdupq_n_u8(0xf5);
    let c_m64 = vdupq_n_s8(-64);
    let stop_v = vdupq_n_u8(stop.unwrap_or(0xff));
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

/// Slim Teddy multi-literal search (`k` in `2..=3`); `places = hay.len() - (k - 1) >= BLOCK`.
#[target_feature(enable = "neon")]
pub(super) fn find_teddy(teddy: &super::Teddy, hay: &[u8]) -> Option<usize> {
    let k = teddy.len();
    let places = hay.len().checked_sub(k - 1)?;
    debug_assert!(k == 2 || k == 3);
    debug_assert!(places >= BLOCK);

    let nib = vdupq_n_u8(0x0f);
    let lo0 = load(&teddy.lo[0]);
    let hi0 = load(&teddy.hi[0]);
    let lo1 = load(&teddy.lo[1]);
    let hi1 = load(&teddy.hi[1]);
    let s0 = &hay[..places];
    let s1 = &hay[1..1 + places];

    let step = |lo: uint8x16_t, hi: uint8x16_t, b: &[u8; BLOCK]| {
        let v = load(b);
        vandq_u8(
            vqtbl1q_u8(lo, vandq_u8(v, nib)),
            vqtbl1q_u8(hi, vshrq_n_u8::<4>(v)),
        )
    };
    let first_hit = |cand: uint8x16_t| -> Option<usize> {
        let m = mask(vtstq_u8(cand, cand));
        (m != 0).then(|| m.trailing_zeros() as usize / PER_BYTE)
    };

    if k == 2 {
        let cand2 =
            |a: &[u8; BLOCK], b: &[u8; BLOCK]| vandq_u8(step(lo0, hi0, a), step(lo1, hi1, b));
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
            let any = vorrq_u8(vorrq_u8(c0, c1), vorrq_u8(c2, c3));
            if vmaxvq_u8(any) != 0 {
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
        let lo2 = load(&teddy.lo[2]);
        let hi2 = load(&teddy.hi[2]);
        let s2 = &hay[2..2 + places];
        let cand3 = |a: &[u8; BLOCK], b: &[u8; BLOCK], c: &[u8; BLOCK]| {
            vandq_u8(
                vandq_u8(step(lo0, hi0, a), step(lo1, hi1, b)),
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
            let any = vorrq_u8(vorrq_u8(c0, c1), vorrq_u8(c2, c3));
            if vmaxvq_u8(any) != 0 {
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

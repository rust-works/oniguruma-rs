//! `utf8.c`, with `USE_RFC3629_RANGE`.

use super::{ascii_code_to_lower_case, byte_at, unicode, Encoding};
use crate::types::{
    OnigCaseFoldType, OnigCodePoint, ONIGERR_INVALID_CODE_POINT_VALUE,
    ONIGERR_TOO_BIG_WIDE_CHAR_VALUE,
};

/// `EncLen_UTF8`: continuation bytes and `0xf5..` count as one.
static ENC_LEN_UTF8: [u8; 256] = {
    let mut t = [1u8; 256];
    let mut c = 0xc0;
    while c <= 0xf4 {
        t[c] = if c < 0xe0 {
            2
        } else if c < 0xf0 {
            3
        } else {
            4
        };
        c += 1;
    }
    t
};

fn is_lead(c: u8) -> bool {
    c & 0xc0 != 0x80
}

#[inline(always)]
pub(crate) fn mbc_enc_len(c: u8) -> usize {
    usize::from(ENC_LEN_UTF8[usize::from(c)])
}

pub(super) fn is_valid_mbc_string(s: &[u8], mut p: usize, end: usize) -> bool {
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    if p >= end {
        return true;
    }
    let Some(mut bytes) = s.get(p..end) else {
        while p < end {
            let c = byte_at(s, p);
            if !is_lead(c) {
                return false;
            }
            p += 1;
            for _ in 1..mbc_enc_len(c) {
                if p == end || is_lead(byte_at(s, p)) {
                    return false;
                }
                p += 1;
            }
        }
        return true;
    };
    while !bytes.is_empty() {
        while let Some((chunk, rest)) = bytes.split_first_chunk::<8>() {
            if u64::from_ne_bytes(*chunk) & HIGH_BITS != 0 {
                break;
            }
            bytes = rest;
        }
        while let Some((&c, rest)) = bytes.split_first() {
            if c < 0x80 {
                bytes = rest;
            } else {
                if !is_lead(c) {
                    return false;
                }
                let len = mbc_enc_len(c);
                if len > bytes.len() {
                    return false;
                }
                if bytes[1..len].iter().any(|&b| is_lead(b)) {
                    return false;
                }
                bytes = &bytes[len..];
                break;
            }
        }
    }
    true
}

/// A character cut off by `end` decodes from the bytes there are.
#[inline]
pub(super) fn mbc_to_code(s: &[u8], p: usize, end: usize) -> OnigCodePoint {
    let trail = |c: u8| OnigCodePoint::from(c & 0x3f);
    match s.get(p..end) {
        Some(&[a, ..]) if a < 0xc0 => OnigCodePoint::from(a),
        Some(&[a, b, ..]) if a < 0xe0 => OnigCodePoint::from(a & 0x1f) << 6 | trail(b),
        Some(&[a, b, c, ..]) if (0xe0..0xf0).contains(&a) => {
            OnigCodePoint::from(a & 0x0f) << 12 | trail(b) << 6 | trail(c)
        }
        _ => mbc_to_code_slow(s, p, end),
    }
}

#[inline(never)]
fn mbc_to_code_slow(s: &[u8], p: usize, end: usize) -> OnigCodePoint {
    let c = byte_at(s, p);
    let len = mbc_enc_len(c).min(end.saturating_sub(p));
    let mut n = OnigCodePoint::from(c);
    if len > 1 {
        n &= (1 << (7 - len)) - 1;
        for i in 1..len {
            n = (n << 6) | OnigCodePoint::from(byte_at(s, p + i) & 0x3f);
        }
    }
    n
}

pub(super) fn code_to_mbclen(code: OnigCodePoint) -> i32 {
    if code & 0xffff_ff80 == 0 {
        1
    } else if code & 0xffff_f800 == 0 {
        2
    } else if code & 0xffff_0000 == 0 {
        3
    } else if code & 0xffe0_0000 == 0 {
        4
    } else {
        ONIGERR_INVALID_CODE_POINT_VALUE
    }
}

pub(super) fn code_to_mbc(code: OnigCodePoint, buf: &mut [u8]) -> i32 {
    let trail = |shift: u32| (((code >> shift) & 0x3f) | 0x80) as u8;
    if code & 0xffff_ff80 == 0 {
        buf[0] = code as u8;
        1
    } else if code & 0xffff_f800 == 0 {
        buf[0] = (((code >> 6) & 0x1f) | 0xc0) as u8;
        buf[1] = trail(0);
        2
    } else if code & 0xffff_0000 == 0 {
        buf[0] = (((code >> 12) & 0x0f) | 0xe0) as u8;
        buf[1] = trail(6);
        buf[2] = trail(0);
        3
    } else if code & 0xffe0_0000 == 0 {
        buf[0] = (((code >> 18) & 0x07) | 0xf0) as u8;
        buf[1] = trail(12);
        buf[2] = trail(6);
        buf[3] = trail(0);
        4
    } else {
        ONIGERR_TOO_BIG_WIDE_CHAR_VALUE
    }
}

pub(super) fn mbc_case_fold(
    flag: OnigCaseFoldType,
    s: &[u8],
    pp: &mut usize,
    end: usize,
    fold: &mut [u8],
) -> usize {
    let c = byte_at(s, *pp);
    if c < 128 {
        fold[0] = ascii_code_to_lower_case(c);
        *pp += 1;
        1
    } else {
        unicode::onigenc_unicode_mbc_case_fold(Encoding::Utf8, flag, s, pp, end, fold)
    }
}

pub(super) fn left_adjust_char_head(s: &[u8], start: usize, mut p: usize) -> usize {
    if p <= start {
        return p;
    }
    let Some(slice) = s.get(..=p) else {
        return p;
    };
    while !is_lead(slice[p]) && p > start {
        p -= 1;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_way_to_a_code_is_the_same() {
        for a in 0..=255 {
            for b in [0, 0x7f, 0x80, 0xa5, 0xbf, 0xc3, 0xff] {
                for c in [0, 0x80, 0x9a, 0xff] {
                    let s = [b'x', a, b, c, 0x81, b'y'];
                    for end in 1..=s.len() {
                        assert_eq!(mbc_to_code(&s, 1, end), mbc_to_code_slow(&s, 1, end));
                    }
                }
            }
        }
    }
}

//! The encoding layer: `regenc.[ch]`, `utf8.c`, `ascii.c` and `unicode.c`.
//!
//! C's `OnigEncoding` (a pointer to a table of functions) is the [`Encoding`] enum, and its
//! members are methods of the same names. A C `UChar* p` is a slice `s` holding the whole string
//! and an offset `p` into it, so a function that reads at `end`, or before `p`, still can.
//! A read past the end of the slice sees a zero byte: C reads the terminator or whatever follows.

pub mod ascii;
mod tables;
pub mod unicode;
pub mod utf8;

use crate::types::{
    OnigCaseFoldType, OnigCodePoint, OnigCtype, ONIGENC_CTYPE_WORD,
    ONIGERR_INVALID_CODE_POINT_VALUE, ONIG_NO_SUPPORT_CONFIG,
};

pub use ascii::{ascii_code_to_lower_case, is_ascii_code_ctype};
pub use unicode::{
    onig_is_in_code_range, onigenc_egcb_is_break_position, onigenc_wb_is_break_position, Ranges,
};

pub const ASCII_LIMIT: OnigCodePoint = 127;
pub const NEWLINE_CODE: u8 = 0x0a;
pub const MAX_CODE_POINT: OnigCodePoint = !0;

pub const ONIGENC_CODE_TO_MBC_MAXLEN: usize = 7;
pub const ONIGENC_MBC_CASE_FOLD_MAXLEN: usize = 18;
pub const ONIGENC_MAX_COMP_CASE_FOLD_CODE_LEN: usize = 3;
pub const ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM: usize = 13;

pub const ENC_FLAG_ASCII_COMPATIBLE: u32 = 1 << 0;
pub const ENC_FLAG_UNICODE: u32 = 1 << 1;
pub const ENC_FLAG_SKIP_OFFSET_MASK: u32 = 7 << 2;
pub const ENC_FLAG_SKIP_OFFSET_0: u32 = 0;
pub const ENC_FLAG_SKIP_OFFSET_1: u32 = 1 << 2;
pub const ENC_FLAG_SKIP_OFFSET_1_OR_0: u32 = 7 << 2;

/// `OnigCaseFoldCodeItem`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnigCaseFoldCodeItem {
    /// Byte length of the original character(s).
    pub byte_len: usize,
    /// Number of code points in `code`.
    pub code_len: usize,
    pub code: [OnigCodePoint; ONIGENC_MAX_COMP_CASE_FOLD_CODE_LEN],
}

/// The array `get_case_fold_codes_by_str` fills.
pub type CaseFoldCodeItems = [OnigCaseFoldCodeItem; ONIGENC_GET_CASE_FOLD_CODES_MAX_NUM];

/// The byte at `p`, or zero past the end of `s`.
#[inline]
pub(crate) fn byte_at(s: &[u8], p: usize) -> u8 {
    s.get(p).copied().unwrap_or(0)
}

/// `OnigEncoding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Ascii,
    Utf8,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "US-ASCII",
            Self::Utf8 => "UTF-8",
        }
    }

    #[inline]
    pub fn max_enc_len(self) -> usize {
        match self {
            Self::Ascii => 1,
            Self::Utf8 => 4,
        }
    }

    #[inline]
    pub fn min_enc_len(self) -> usize {
        1
    }

    pub fn flag(self) -> u32 {
        match self {
            Self::Ascii => ENC_FLAG_ASCII_COMPATIBLE | ENC_FLAG_SKIP_OFFSET_1,
            Self::Utf8 => {
                ENC_FLAG_ASCII_COMPATIBLE | ENC_FLAG_UNICODE | ENC_FLAG_SKIP_OFFSET_1_OR_0
            }
        }
    }

    /// `ENC_GET_SKIP_OFFSET`.
    pub fn skip_offset(self) -> u32 {
        (self.flag() & ENC_FLAG_SKIP_OFFSET_MASK) >> 2
    }

    /// `ONIGENC_IS_UNICODE_ENCODING`.
    #[inline]
    pub fn is_unicode_encoding(self) -> bool {
        self == Self::Utf8
    }

    /// `ONIGENC_IS_SINGLEBYTE`.
    #[inline]
    pub fn is_singlebyte(self) -> bool {
        self.max_enc_len() == 1
    }

    /// The length the lead byte at `p` announces; it is not checked against what follows.
    #[inline]
    pub fn mbc_enc_len(self, s: &[u8], p: usize) -> usize {
        self.mbc_enc_len_byte(byte_at(s, p))
    }

    /// The length the lead byte `c` announces; it is not checked against what follows.
    #[inline(always)]
    pub(crate) fn mbc_enc_len_byte(self, c: u8) -> usize {
        match self {
            Self::Ascii => 1,
            Self::Utf8 => utf8::mbc_enc_len(c),
        }
    }

    /// `ONIGENC_IS_MBC_HEAD`.
    #[inline]
    pub fn is_mbc_head(self, s: &[u8], p: usize) -> bool {
        self.mbc_enc_len(s, p) != 1
    }

    #[inline]
    pub fn is_mbc_newline(self, s: &[u8], p: usize, end: usize) -> bool {
        p < end && byte_at(s, p) == NEWLINE_CODE
    }

    #[inline]
    pub fn mbc_to_code(self, s: &[u8], p: usize, end: usize) -> OnigCodePoint {
        match self {
            Self::Ascii => OnigCodePoint::from(byte_at(s, p)),
            Self::Utf8 => utf8::mbc_to_code(s, p, end),
        }
    }

    /// The encoded length of `code`, or a negative error code.
    pub fn code_to_mbclen(self, code: OnigCodePoint) -> i32 {
        match self {
            Self::Ascii => {
                if code < 0x100 {
                    1
                } else {
                    ONIGERR_INVALID_CODE_POINT_VALUE
                }
            }
            Self::Utf8 => utf8::code_to_mbclen(code),
        }
    }

    /// Writes `code` to `buf` and returns its length, or a negative error code.
    pub fn code_to_mbc(self, code: OnigCodePoint, buf: &mut [u8]) -> i32 {
        match self {
            Self::Ascii => {
                buf[0] = (code & 0xff) as u8;
                1
            }
            Self::Utf8 => utf8::code_to_mbc(code, buf),
        }
    }

    /// Folds the character at `*pp` into `fold` (at least `ONIGENC_MBC_CASE_FOLD_MAXLEN` bytes),
    /// advances `*pp` and returns the number of bytes written.
    pub fn mbc_case_fold(
        self,
        flag: OnigCaseFoldType,
        s: &[u8],
        pp: &mut usize,
        end: usize,
        fold: &mut [u8],
    ) -> usize {
        match self {
            Self::Ascii => ascii::mbc_case_fold(s, pp, fold),
            Self::Utf8 => utf8::mbc_case_fold(flag, s, pp, end, fold),
        }
    }

    pub fn apply_all_case_fold<F>(self, flag: OnigCaseFoldType, mut f: F) -> i32
    where
        F: FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
    {
        match self {
            Self::Ascii => ascii::onigenc_ascii_apply_all_case_fold(&mut f),
            Self::Utf8 => unicode::onigenc_unicode_apply_all_case_fold(flag, &mut f),
        }
    }

    /// Fills `items` with the other spellings of the string starting at `p`; returns how many.
    pub fn get_case_fold_codes_by_str(
        self,
        flag: OnigCaseFoldType,
        s: &[u8],
        p: usize,
        end: usize,
        items: &mut CaseFoldCodeItems,
    ) -> usize {
        match self {
            Self::Ascii => ascii::onigenc_ascii_get_case_fold_codes_by_str(s, p, items),
            Self::Utf8 => {
                unicode::onigenc_unicode_get_case_fold_codes_by_str(self, flag, s, p, end, items)
            }
        }
    }

    /// The ctype of the property named by `s[p..end]`, or a negative error code.
    pub fn property_name_to_ctype(self, s: &[u8], p: usize, end: usize) -> i32 {
        match self {
            Self::Ascii => ascii::onigenc_minimum_property_name_to_ctype(self, s, p, end),
            Self::Utf8 => unicode::onigenc_unicode_property_name_to_ctype(self, s, p, end),
        }
    }

    #[inline]
    pub fn is_code_ctype(self, code: OnigCodePoint, ctype: OnigCtype) -> bool {
        match self {
            Self::Ascii => code < 128 && is_ascii_code_ctype(code, ctype),
            Self::Utf8 => unicode::onigenc_unicode_is_code_ctype(code, ctype),
        }
    }

    /// `ONIGENC_IS_CODE_WORD`.
    #[inline]
    pub fn is_code_word(self, code: OnigCodePoint) -> bool {
        match self {
            Self::Ascii => self.is_code_ctype(code, ONIGENC_CTYPE_WORD),
            Self::Utf8 => unicode::is_code_word(code),
        }
    }

    /// `get_ctype_code_range`: `(sb_out, ranges)`, where `ranges` is `[n, from1, to1, ...]`.
    pub fn get_ctype_code_range(
        self,
        ctype: OnigCtype,
    ) -> Result<(OnigCodePoint, &'static [OnigCodePoint]), i32> {
        match self {
            Self::Ascii => Err(ONIG_NO_SUPPORT_CONFIG),
            Self::Utf8 => Ok((0x80, unicode::onigenc_unicode_ctype_code_range(ctype)?)),
        }
    }

    /// The start of the character holding `p`, looking no further back than `start`.
    #[inline]
    pub fn left_adjust_char_head(self, s: &[u8], start: usize, p: usize) -> usize {
        match self {
            Self::Ascii => p,
            Self::Utf8 => utf8::left_adjust_char_head(s, start, p),
        }
    }

    #[inline]
    pub fn is_allowed_reverse_match(self, _s: &[u8], _p: usize, _end: usize) -> bool {
        true
    }

    pub fn is_valid_mbc_string(self, s: &[u8], p: usize, end: usize) -> bool {
        match self {
            Self::Ascii => true,
            Self::Utf8 => utf8::is_valid_mbc_string(s, p, end),
        }
    }

    /// `ONIGENC_IS_MBC_WORD`.
    pub fn is_mbc_word(self, s: &[u8], p: usize, end: usize) -> bool {
        self.is_code_word(self.mbc_to_code(s, p, end))
    }

    /// `onigenc_is_mbc_word_ascii`.
    pub fn is_mbc_word_ascii(self, s: &[u8], p: usize, end: usize) -> bool {
        let code = self.mbc_to_code(s, p, end);
        code <= ASCII_LIMIT && is_ascii_code_ctype(code, ONIGENC_CTYPE_WORD)
    }
}

/// `onigenc_get_prev_char_head`: `None` when `p` is at or before `start`.
#[inline]
pub fn onigenc_get_prev_char_head(
    enc: Encoding,
    s: &[u8],
    start: usize,
    p: usize,
) -> Option<usize> {
    if p <= start {
        None
    } else {
        Some(enc.left_adjust_char_head(s, start, p - 1))
    }
}

/// `onigenc_get_right_adjust_char_head`.
pub fn onigenc_get_right_adjust_char_head(
    enc: Encoding,
    s: &[u8],
    start: usize,
    p: usize,
) -> usize {
    let mut q = enc.left_adjust_char_head(s, start, p);
    if q < p {
        q += enc.mbc_enc_len(s, q);
    }
    q
}

/// `onigenc_get_right_adjust_char_head_with_prev`: the adjusted position and the head before it.
pub fn onigenc_get_right_adjust_char_head_with_prev(
    enc: Encoding,
    s: &[u8],
    start: usize,
    p: usize,
) -> (usize, Option<usize>) {
    let q = enc.left_adjust_char_head(s, start, p);
    if q < p {
        (q + enc.mbc_enc_len(s, q), Some(q))
    } else {
        (q, onigenc_get_prev_char_head(enc, s, start, q))
    }
}

/// `onigenc_step_back`: `n` characters back from `p`, `None` if that passes `start`.
pub fn onigenc_step_back(
    enc: Encoding,
    s: &[u8],
    start: usize,
    mut p: usize,
    mut n: i32,
) -> Option<usize> {
    if n <= 0 {
        return Some(p);
    }
    match enc {
        Encoding::Ascii => p.checked_sub(n as usize).filter(|&q| q >= start),
        Encoding::Utf8 => {
            while n > 0 {
                n -= 1;
                if p <= start {
                    return None;
                }
                p = utf8::left_adjust_char_head(s, start, p - 1);
            }
            Some(p)
        }
    }
}

/// `onigenc_step`: `n` characters on from `p`, `None` if that passes `end`.
pub fn onigenc_step(
    enc: Encoding,
    s: &[u8],
    mut p: usize,
    end: usize,
    mut n: i32,
) -> Option<usize> {
    if n <= 0 {
        return (p <= end).then_some(p);
    }
    match enc {
        Encoding::Ascii => p.checked_add(n as usize).filter(|&q| q <= end),
        Encoding::Utf8 => {
            while n > 0 {
                if p > end {
                    return None;
                }
                n -= 1;
                p += utf8::mbc_enc_len(byte_at(s, p));
            }
            (p <= end).then_some(p)
        }
    }
}

/// `onigenc_strlen`: the number of characters; a truncated last one counts.
pub fn onigenc_strlen(enc: Encoding, s: &[u8], mut p: usize, end: usize) -> usize {
    if p >= end {
        return 0;
    }
    match enc {
        Encoding::Ascii => end - p,
        Encoding::Utf8 => {
            let mut n = 0;
            if let Some(slice) = s.get(..end) {
                while p < end {
                    p += utf8::mbc_enc_len(slice[p]);
                    n += 1;
                }
            } else {
                while p < end {
                    p += utf8::mbc_enc_len(byte_at(s, p));
                    n += 1;
                }
            }
            n
        }
    }
}

/// `onigenc_with_ascii_strncmp`: zero when the first `n` characters at `p` are those of `sascii`.
pub fn onigenc_with_ascii_strncmp(
    enc: Encoding,
    s: &[u8],
    mut p: usize,
    end: usize,
    sascii: &[u8],
    n: usize,
) -> i32 {
    for i in 0..n {
        let a = i32::from(byte_at(sascii, i));
        if p >= end {
            return a;
        }
        let x = a.wrapping_sub(enc.mbc_to_code(s, p, end) as i32);
        if x != 0 {
            return x;
        }
        p += enc.mbc_enc_len(s, p);
    }
    0
}

#[cfg(test)]
mod tests;

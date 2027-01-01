//! `ascii.c`, and the ASCII parts of `regenc.c`.

use super::{
    byte_at, onigenc_strlen, onigenc_with_ascii_strncmp, tables::ctype, CaseFoldCodeItems,
    Encoding, OnigCaseFoldCodeItem,
};
use crate::types::*;

/// `ONIGENC_ASCII_CODE_TO_LOWER_CASE`.
#[inline]
pub fn ascii_code_to_lower_case(c: u8) -> u8 {
    ctype::ASCII_TO_LOWER_CASE_TABLE[usize::from(c)]
}

/// `ONIGENC_IS_ASCII_CODE_CTYPE`; `code` must be below 256.
#[inline]
pub fn is_ascii_code_ctype(code: OnigCodePoint, ctype: OnigCtype) -> bool {
    ctype::ASCII_CTYPE_TABLE[code as usize] & (1u32.wrapping_shl(ctype) as u16) != 0
}

pub(super) fn mbc_case_fold(s: &[u8], pp: &mut usize, lower: &mut [u8]) -> usize {
    lower[0] = ascii_code_to_lower_case(byte_at(s, *pp));
    *pp += 1;
    1
}

pub(super) fn onigenc_ascii_apply_all_case_fold(
    f: &mut impl FnMut(OnigCodePoint, &[OnigCodePoint]) -> i32,
) -> i32 {
    // OnigAsciiLowerMap
    for upper in 0x41..=0x5au32 {
        let lower = upper + 0x20;
        let r = f(upper, &[lower]);
        if r != 0 {
            return r;
        }
        let r = f(lower, &[upper]);
        if r != 0 {
            return r;
        }
    }
    0
}

pub(super) fn onigenc_ascii_get_case_fold_codes_by_str(
    s: &[u8],
    p: usize,
    items: &mut CaseFoldCodeItems,
) -> usize {
    let c = byte_at(s, p);
    let other = match c {
        b'A'..=b'Z' => c + 0x20,
        b'a'..=b'z' => c - 0x20,
        _ => return 0,
    };
    items[0] = OnigCaseFoldCodeItem {
        byte_len: 1,
        code_len: 1,
        code: [OnigCodePoint::from(other), 0, 0],
    };
    1
}

/// The POSIX bracket names; matched case-sensitively.
pub(super) fn onigenc_minimum_property_name_to_ctype(
    enc: Encoding,
    s: &[u8],
    p: usize,
    end: usize,
) -> i32 {
    static PBS: [(&[u8], OnigCtype); 14] = [
        (b"Alnum", ONIGENC_CTYPE_ALNUM),
        (b"Alpha", ONIGENC_CTYPE_ALPHA),
        (b"Blank", ONIGENC_CTYPE_BLANK),
        (b"Cntrl", ONIGENC_CTYPE_CNTRL),
        (b"Digit", ONIGENC_CTYPE_DIGIT),
        (b"Graph", ONIGENC_CTYPE_GRAPH),
        (b"Lower", ONIGENC_CTYPE_LOWER),
        (b"Print", ONIGENC_CTYPE_PRINT),
        (b"Punct", ONIGENC_CTYPE_PUNCT),
        (b"Space", ONIGENC_CTYPE_SPACE),
        (b"Upper", ONIGENC_CTYPE_UPPER),
        (b"XDigit", ONIGENC_CTYPE_XDIGIT),
        (b"ASCII", ONIGENC_CTYPE_ASCII),
        (b"Word", ONIGENC_CTYPE_WORD),
    ];
    let len = onigenc_strlen(enc, s, p, end);
    for &(name, ctype) in &PBS {
        if len == name.len() && onigenc_with_ascii_strncmp(enc, s, p, end, name, len) == 0 {
            return ctype as i32;
        }
    }
    ONIGERR_INVALID_CHAR_PROPERTY_NAME
}

/// A default for an optional callout argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutDefault {
    Long(i64),
    Char(u8),
}

/// One `(*NAME)` callout that `ascii.c`'s `init` registers.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinCallout {
    pub name: &'static [u8],
    /// `ONIG_CALLOUT_IN_*`.
    pub callout_in: u32,
    /// The `ONIG_TYPE_*` bits of each argument.
    pub arg_types: &'static [u32],
    /// Defaults of the last `opt_defaults.len()` arguments.
    pub opt_defaults: &'static [CalloutDefault],
}

/// The builtin callouts, in registration order: the index is the C library's `name_id`.
pub static BUILTIN_CALLOUTS: [BuiltinCallout; 7] = {
    const fn callout(
        name: &'static [u8],
        callout_in: u32,
        arg_types: &'static [u32],
        opt_defaults: &'static [CalloutDefault],
    ) -> BuiltinCallout {
        BuiltinCallout {
            name,
            callout_in,
            arg_types,
            opt_defaults,
        }
    }
    [
        callout(b"FAIL", ONIG_CALLOUT_IN_PROGRESS, &[], &[]),
        callout(b"MISMATCH", ONIG_CALLOUT_IN_PROGRESS, &[], &[]),
        callout(
            b"MAX",
            ONIG_CALLOUT_IN_BOTH,
            &[ONIG_TYPE_TAG | ONIG_TYPE_LONG, ONIG_TYPE_CHAR],
            &[CalloutDefault::Char(b'X')],
        ),
        callout(
            b"ERROR",
            ONIG_CALLOUT_IN_PROGRESS,
            &[ONIG_TYPE_LONG],
            &[CalloutDefault::Long(ONIG_ABORT as i64)],
        ),
        callout(
            b"COUNT",
            ONIG_CALLOUT_IN_BOTH,
            &[ONIG_TYPE_CHAR],
            &[CalloutDefault::Char(b'>')],
        ),
        callout(
            b"TOTAL_COUNT",
            ONIG_CALLOUT_IN_BOTH,
            &[ONIG_TYPE_CHAR],
            &[CalloutDefault::Char(b'>')],
        ),
        callout(
            b"CMP",
            ONIG_CALLOUT_IN_PROGRESS,
            &[
                ONIG_TYPE_TAG | ONIG_TYPE_LONG,
                ONIG_TYPE_STRING,
                ONIG_TYPE_TAG | ONIG_TYPE_LONG,
            ],
            &[],
        ),
    ]
};

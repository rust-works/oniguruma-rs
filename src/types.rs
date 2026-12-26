//! Shared types and constants of `oniguruma.h` and `regint.h`. Byte-code and match-time types
//! belong to the compiler and matcher.

pub use crate::error::codes::*;

pub type OnigCodePoint = u32;
pub type OnigCtype = u32;
/// A distance in bytes; `INFINITE_LEN` is unbounded.
pub type OnigLen = u32;
/// The type of a set of `ONIG_OPTION_*` bits.
pub type OnigOptionType = u32;
pub type OnigCaseFoldType = u32;
/// One bit per capture group up to 31; bit 0 stands for all the higher ones.
pub type MemStatusType = u32;

pub const ONIGENC_CASE_FOLD_ASCII_ONLY: OnigCaseFoldType = 1;
pub const ONIGENC_CASE_FOLD_TURKISH_AZERI: OnigCaseFoldType = 1 << 20;
pub const INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR: OnigCaseFoldType = 1 << 30;
pub const ONIGENC_CASE_FOLD_MIN: OnigCaseFoldType = INTERNAL_ONIGENC_CASE_FOLD_MULTI_CHAR;
/// `OnigDefaultCaseFoldFlag`, which nothing in scope changes.
pub const ONIGENC_CASE_FOLD_DEFAULT: OnigCaseFoldType = ONIGENC_CASE_FOLD_MIN;

// character types
pub const ONIGENC_CTYPE_NEWLINE: OnigCtype = 0;
pub const ONIGENC_CTYPE_ALPHA: OnigCtype = 1;
pub const ONIGENC_CTYPE_BLANK: OnigCtype = 2;
pub const ONIGENC_CTYPE_CNTRL: OnigCtype = 3;
pub const ONIGENC_CTYPE_DIGIT: OnigCtype = 4;
pub const ONIGENC_CTYPE_GRAPH: OnigCtype = 5;
pub const ONIGENC_CTYPE_LOWER: OnigCtype = 6;
pub const ONIGENC_CTYPE_PRINT: OnigCtype = 7;
pub const ONIGENC_CTYPE_PUNCT: OnigCtype = 8;
pub const ONIGENC_CTYPE_SPACE: OnigCtype = 9;
pub const ONIGENC_CTYPE_UPPER: OnigCtype = 10;
pub const ONIGENC_CTYPE_XDIGIT: OnigCtype = 11;
pub const ONIGENC_CTYPE_WORD: OnigCtype = 12;
pub const ONIGENC_CTYPE_ALNUM: OnigCtype = 13;
pub const ONIGENC_CTYPE_ASCII: OnigCtype = 14;
pub const ONIGENC_MAX_STD_CTYPE: OnigCtype = ONIGENC_CTYPE_ASCII;

// options
/// The same as [`ONIG_OPTION_NONE`].
pub const ONIG_OPTION_DEFAULT: OnigOptionType = ONIG_OPTION_NONE;
/// No options.
pub const ONIG_OPTION_NONE: OnigOptionType = 0;
/// `(?i)`: case is ignored, by Unicode case folding.
pub const ONIG_OPTION_IGNORECASE: OnigOptionType = 1;
/// `(?x)`: white space and `#` comments in the pattern are ignored.
pub const ONIG_OPTION_EXTEND: OnigOptionType = ONIG_OPTION_IGNORECASE << 1;
/// `.` also matches a newline: Perl's `(?s)`.
pub const ONIG_OPTION_MULTILINE: OnigOptionType = ONIG_OPTION_EXTEND << 1;
/// `^` and `$` match only at the start of the subject and at its end (or before a newline that
/// ends it), not at every line. Perl_NG always has it, unless
/// [`ONIG_OPTION_NEGATE_SINGLELINE`] or `(?m)` takes it away.
pub const ONIG_OPTION_SINGLELINE: OnigOptionType = ONIG_OPTION_MULTILINE << 1;
/// Finds the longest match, not the first one that the pattern leads to.
pub const ONIG_OPTION_FIND_LONGEST: OnigOptionType = ONIG_OPTION_SINGLELINE << 1;
/// Empty matches are passed over.
pub const ONIG_OPTION_FIND_NOT_EMPTY: OnigOptionType = ONIG_OPTION_FIND_LONGEST << 1;
/// Clears [`ONIG_OPTION_SINGLELINE`] where the syntax sets it.
pub const ONIG_OPTION_NEGATE_SINGLELINE: OnigOptionType = ONIG_OPTION_FIND_NOT_EMPTY << 1;
/// `(...)` does not capture; only named groups do.
pub const ONIG_OPTION_DONT_CAPTURE_GROUP: OnigOptionType = ONIG_OPTION_NEGATE_SINGLELINE << 1;
/// `(...)` captures even in a pattern that has named groups, where by default only those
/// do. jq always sets it.
pub const ONIG_OPTION_CAPTURE_GROUP: OnigOptionType = ONIG_OPTION_DONT_CAPTURE_GROUP << 1;
pub const ONIG_OPTION_NOTBOL: OnigOptionType = ONIG_OPTION_CAPTURE_GROUP << 1;
pub const ONIG_OPTION_NOTEOL: OnigOptionType = ONIG_OPTION_NOTBOL << 1;
pub const ONIG_OPTION_POSIX_REGION: OnigOptionType = ONIG_OPTION_NOTEOL << 1;
pub const ONIG_OPTION_CHECK_VALIDITY_OF_STRING: OnigOptionType = ONIG_OPTION_POSIX_REGION << 1;
/// `(?I)`: only ASCII letters are matched without regard to case.
pub const ONIG_OPTION_IGNORECASE_IS_ASCII: OnigOptionType =
    ONIG_OPTION_CHECK_VALIDITY_OF_STRING << 3;
/// `(?W)`: `\w`, `\b` and `[[:word:]]` are ASCII only.
pub const ONIG_OPTION_WORD_IS_ASCII: OnigOptionType = ONIG_OPTION_IGNORECASE_IS_ASCII << 1;
/// `(?D)`: `\d` and `[[:digit:]]` are ASCII only.
pub const ONIG_OPTION_DIGIT_IS_ASCII: OnigOptionType = ONIG_OPTION_WORD_IS_ASCII << 1;
/// `(?S)`: `\s` and `[[:space:]]` are ASCII only.
pub const ONIG_OPTION_SPACE_IS_ASCII: OnigOptionType = ONIG_OPTION_DIGIT_IS_ASCII << 1;
/// `(?P)`: all the POSIX brackets, `\w`, `\d` and `\s` are ASCII only.
pub const ONIG_OPTION_POSIX_IS_ASCII: OnigOptionType = ONIG_OPTION_SPACE_IS_ASCII << 1;
/// `(?y{g})`: `\X` and `\y` go by extended grapheme clusters, as they do by default.
pub const ONIG_OPTION_TEXT_SEGMENT_EXTENDED_GRAPHEME_CLUSTER: OnigOptionType =
    ONIG_OPTION_POSIX_IS_ASCII << 1;
/// `(?y{w})`: `\X` and `\y` go by words.
pub const ONIG_OPTION_TEXT_SEGMENT_WORD: OnigOptionType =
    ONIG_OPTION_TEXT_SEGMENT_EXTENDED_GRAPHEME_CLUSTER << 1;
pub const ONIG_OPTION_NOT_BEGIN_STRING: OnigOptionType = ONIG_OPTION_TEXT_SEGMENT_WORD << 1;
pub const ONIG_OPTION_NOT_END_STRING: OnigOptionType = ONIG_OPTION_NOT_BEGIN_STRING << 1;
pub const ONIG_OPTION_NOT_BEGIN_POSITION: OnigOptionType = ONIG_OPTION_NOT_END_STRING << 1;
pub const ONIG_OPTION_CALLBACK_EACH_MATCH: OnigOptionType = ONIG_OPTION_NOT_BEGIN_POSITION << 1;
pub const ONIG_OPTION_MATCH_WHOLE_STRING: OnigOptionType = ONIG_OPTION_CALLBACK_EACH_MATCH << 1;

pub const ONIG_MAX_CAPTURE_NUM: i32 = 2_147_483_647;
pub const ONIG_MAX_BACKREF_NUM: i32 = 1000;
pub const ONIG_MAX_REPEAT_NUM: i32 = 100_000;
pub const ONIG_MAX_MULTI_BYTE_RANGES_NUM: i32 = 10_000;
pub const ONIG_MAX_CAPTURE_HISTORY_GROUP: i32 = 31;
pub const ONIG_REGION_NOTPOS: i32 = -1;
pub const ONIG_NREGION: usize = 10;

/// The parse depth limit of [`Regex::new`](crate::Regex::new).
pub const DEFAULT_PARSE_DEPTH_LIMIT: u32 = 4096;
pub const INIT_MATCH_STACK_SIZE: usize = 160;
/// 0 is unlimited, here and in the three limits below.
pub const DEFAULT_MATCH_STACK_LIMIT_SIZE: u32 = 0;
pub const DEFAULT_RETRY_LIMIT_IN_MATCH: u64 = 10_000_000;
pub const DEFAULT_RETRY_LIMIT_IN_SEARCH: u64 = 0;
pub const DEFAULT_SUBEXP_CALL_LIMIT_IN_SEARCH: u64 = 0;
pub const DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL: i32 = 20;

pub const CHAR_MAP_SIZE: usize = 256;
pub const INFINITE_LEN: OnigLen = !0;
pub const STEP_BACK_MAX_CHAR_LEN: OnigLen = 65535;
pub const LOOK_BEHIND_MAX_CHAR_LEN: OnigLen = STEP_BACK_MAX_CHAR_LEN;
pub const INFINITE_REPEAT: i32 = -1;

pub const MEM_STATUS_BITS_NUM: i32 = 32;

/// `MEM_STATUS_AT`.
pub fn mem_status_at(stats: MemStatusType, n: i32) -> bool {
    if n < MEM_STATUS_BITS_NUM {
        stats & (1 << n) != 0
    } else {
        stats & 1 != 0
    }
}

/// `MEM_STATUS_AT0`.
pub fn mem_status_at0(stats: MemStatusType, n: i32) -> bool {
    if n > 0 && n < MEM_STATUS_BITS_NUM {
        stats & (1 << n) != 0
    } else {
        stats & 1 != 0
    }
}

/// `MEM_STATUS_ON`: group 0 is never set by number; a group past 31 sets bit 0.
pub fn mem_status_on(stats: &mut MemStatusType, n: i32) {
    if n >= MEM_STATUS_BITS_NUM {
        *stats |= 1;
    } else if n != 0 {
        *stats |= 1 << n;
    }
}

/// `MEM_STATUS_ON_SIMPLE`.
pub fn mem_status_on_simple(stats: &mut MemStatusType, n: i32) {
    if n < MEM_STATUS_BITS_NUM {
        *stats |= 1 << n;
    }
}

/// `MEM_STATUS_LIMIT_AT`.
pub fn mem_status_limit_at(stats: MemStatusType, n: i32) -> bool {
    n < MEM_STATUS_BITS_NUM && stats & (1 << n) != 0
}

/// `MEM_STATUS_LIMIT_ON`.
pub fn mem_status_limit_on(stats: &mut MemStatusType, n: i32) {
    if n < MEM_STATUS_BITS_NUM && n != 0 {
        *stats |= 1 << n;
    }
}

// anchors
pub const ANCR_PREC_READ: u32 = 1 << 0;
pub const ANCR_PREC_READ_NOT: u32 = 1 << 1;
pub const ANCR_LOOK_BEHIND: u32 = 1 << 2;
pub const ANCR_LOOK_BEHIND_NOT: u32 = 1 << 3;
pub const ANCR_BEGIN_BUF: u32 = 1 << 4;
pub const ANCR_BEGIN_LINE: u32 = 1 << 5;
pub const ANCR_BEGIN_POSITION: u32 = 1 << 6;
pub const ANCR_END_BUF: u32 = 1 << 7;
pub const ANCR_SEMI_END_BUF: u32 = 1 << 8;
pub const ANCR_END_LINE: u32 = 1 << 9;
pub const ANCR_WORD_BOUNDARY: u32 = 1 << 10;
pub const ANCR_NO_WORD_BOUNDARY: u32 = 1 << 11;
pub const ANCR_WORD_BEGIN: u32 = 1 << 12;
pub const ANCR_WORD_END: u32 = 1 << 13;
pub const ANCR_ANYCHAR_INF: u32 = 1 << 14;
pub const ANCR_ANYCHAR_INF_ML: u32 = 1 << 15;
pub const ANCR_TEXT_SEGMENT_BOUNDARY: u32 = 1 << 16;
pub const ANCR_NO_TEXT_SEGMENT_BOUNDARY: u32 = 1 << 17;

/// `ANCHOR_HAS_BODY`.
pub fn anchor_has_body(anchor_type: u32) -> bool {
    anchor_type < ANCR_BEGIN_BUF
}

/// `IS_WORD_ANCHOR_TYPE`.
pub fn is_word_anchor_type(anchor_type: u32) -> bool {
    matches!(
        anchor_type,
        ANCR_WORD_BOUNDARY | ANCR_NO_WORD_BOUNDARY | ANCR_WORD_BEGIN | ANCR_WORD_END
    )
}

/// `SINGLE_BYTE_SIZE`: the code points a `BitSet` holds.
pub const SINGLE_BYTE_SIZE: u32 = 256;
pub const BITS_IN_ROOM: u32 = 32;
pub const BITSET_REAL_SIZE: usize = 8;
pub type BitSet = [u32; BITSET_REAL_SIZE];

/// `BITSET_AT`.
#[inline]
pub fn bitset_at(bs: &BitSet, pos: u32) -> bool {
    bs[(pos >> 5) as usize] & (1 << (pos & 0x1f)) != 0
}

/// `BITSET_SET_BIT`.
#[inline]
pub fn bitset_set_bit(bs: &mut BitSet, pos: u32) {
    bs[(pos >> 5) as usize] |= 1 << (pos & 0x1f);
}

/// `BITSET_CLEAR_BIT`.
#[inline]
pub fn bitset_clear_bit(bs: &mut BitSet, pos: u32) {
    bs[(pos >> 5) as usize] &= !(1 << (pos & 0x1f));
}

/// `BITSET_INVERT_BIT`.
#[inline]
pub fn bitset_invert_bit(bs: &mut BitSet, pos: u32) {
    bs[(pos >> 5) as usize] ^= 1 << (pos & 0x1f);
}

// callouts
pub const ONIG_CALLOUT_OF_CONTENTS: u32 = 0;
pub const ONIG_CALLOUT_OF_NAME: u32 = 1;
pub const ONIG_CALLOUT_IN_PROGRESS: u32 = 1;
pub const ONIG_CALLOUT_IN_RETRACTION: u32 = 2;
pub const ONIG_CALLOUT_IN_BOTH: u32 = ONIG_CALLOUT_IN_PROGRESS | ONIG_CALLOUT_IN_RETRACTION;
pub const ONIG_CALLOUT_TYPE_SINGLE: u32 = 0;
pub const ONIG_CALLOUT_TYPE_START_CALL: u32 = 1;
pub const ONIG_CALLOUT_TYPE_BOTH_CALL: u32 = 2;
pub const ONIG_CALLOUT_TYPE_START_MARK_END_CALL: u32 = 3;
pub const ONIG_TYPE_VOID: u32 = 0;
pub const ONIG_TYPE_LONG: u32 = 1 << 0;
pub const ONIG_TYPE_CHAR: u32 = 1 << 1;
pub const ONIG_TYPE_STRING: u32 = 1 << 2;
pub const ONIG_TYPE_POINTER: u32 = 1 << 3;
pub const ONIG_TYPE_TAG: u32 = 1 << 4;
pub const ONIG_CALLOUT_MAX_ARGS_NUM: usize = 4;
pub const ONIG_CALLOUT_DATA_SLOT_NUM: usize = 5;
pub const ONIG_NON_NAME_ID: i32 = -1;
pub const ONIG_NON_CALLOUT_NUM: i32 = 0;

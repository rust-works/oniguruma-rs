//! Error codes (`oniguruma.h`) and their messages (`regerror.c`).
//!
//! `onig_snprintf_with_pattern` is left out: it words warnings only, and Perl_NG raises none.

use alloc::vec::Vec;

use crate::enc::Encoding;

/// The codes an [`Error`](crate::Error) can carry, by their C names. Each is described by the
/// message `onig_error_code_to_str` has for it, where `%n` stands for a quoted name.
pub mod codes {
    /// Success.
    pub const ONIG_NORMAL: i32 = 0;
    /// As an error of `Regex::new`: C returns it for a few patterns, such as `(?<=a{0}b{0})`.
    pub const ONIG_VALUE_IS_NOT_SET: i32 = 1;
    /// `mismatch`
    pub const ONIG_MISMATCH: i32 = -1;
    /// `no support in this configuration`
    pub const ONIG_NO_SUPPORT_CONFIG: i32 = -2;
    /// `abort`
    pub const ONIG_ABORT: i32 = -3;
    /// `fail to memory allocation`
    pub const ONIGERR_MEMORY: i32 = -5;
    /// `undefined type (bug)`
    pub const ONIGERR_TYPE_BUG: i32 = -6;
    /// `internal parser error (bug)`
    pub const ONIGERR_PARSER_BUG: i32 = -11;
    /// `stack error (bug)`
    pub const ONIGERR_STACK_BUG: i32 = -12;
    /// `undefined bytecode (bug)`
    pub const ONIGERR_UNDEFINED_BYTECODE: i32 = -13;
    /// `unexpected bytecode (bug)`
    pub const ONIGERR_UNEXPECTED_BYTECODE: i32 = -14;
    /// `match-stack limit over`
    pub const ONIGERR_MATCH_STACK_LIMIT_OVER: i32 = -15;
    /// `parse depth limit over`
    pub const ONIGERR_PARSE_DEPTH_LIMIT_OVER: i32 = -16;
    /// `retry-limit-in-match over`
    pub const ONIGERR_RETRY_LIMIT_IN_MATCH_OVER: i32 = -17;
    /// `retry-limit-in-search over`
    pub const ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER: i32 = -18;
    /// `subexp-call-limit-in-search over`
    pub const ONIGERR_SUBEXP_CALL_LIMIT_IN_SEARCH_OVER: i32 = -19;
    /// `default multibyte-encoding is not set`
    pub const ONIGERR_DEFAULT_ENCODING_IS_NOT_SET: i32 = -21;
    /// `can't convert to wide-char on specified multibyte-encoding`
    pub const ONIGERR_SPECIFIED_ENCODING_CANT_CONVERT_TO_WIDE_CHAR: i32 = -22;
    /// `fail to initialize`
    pub const ONIGERR_FAIL_TO_INITIALIZE: i32 = -23;
    /// `invalid argument`
    pub const ONIGERR_INVALID_ARGUMENT: i32 = -30;
    /// `end pattern at left brace`
    pub const ONIGERR_END_PATTERN_AT_LEFT_BRACE: i32 = -100;
    /// `end pattern at left bracket`
    pub const ONIGERR_END_PATTERN_AT_LEFT_BRACKET: i32 = -101;
    /// `empty char-class`
    pub const ONIGERR_EMPTY_CHAR_CLASS: i32 = -102;
    /// `premature end of char-class`
    pub const ONIGERR_PREMATURE_END_OF_CHAR_CLASS: i32 = -103;
    /// `end pattern at escape`
    pub const ONIGERR_END_PATTERN_AT_ESCAPE: i32 = -104;
    /// `end pattern at meta`
    pub const ONIGERR_END_PATTERN_AT_META: i32 = -105;
    /// `end pattern at control`
    pub const ONIGERR_END_PATTERN_AT_CONTROL: i32 = -106;
    /// `invalid meta-code syntax`
    pub const ONIGERR_META_CODE_SYNTAX: i32 = -108;
    /// `invalid control-code syntax`
    pub const ONIGERR_CONTROL_CODE_SYNTAX: i32 = -109;
    /// `char-class value at end of range`
    pub const ONIGERR_CHAR_CLASS_VALUE_AT_END_OF_RANGE: i32 = -110;
    /// `char-class value at start of range`
    pub const ONIGERR_CHAR_CLASS_VALUE_AT_START_OF_RANGE: i32 = -111;
    /// `unmatched range specifier in char-class`
    pub const ONIGERR_UNMATCHED_RANGE_SPECIFIER_IN_CHAR_CLASS: i32 = -112;
    /// `target of repeat operator is not specified`
    pub const ONIGERR_TARGET_OF_REPEAT_OPERATOR_NOT_SPECIFIED: i32 = -113;
    /// `target of repeat operator is invalid`
    pub const ONIGERR_TARGET_OF_REPEAT_OPERATOR_INVALID: i32 = -114;
    /// `nested repeat operator`
    pub const ONIGERR_NESTED_REPEAT_OPERATOR: i32 = -115;
    /// `unmatched close parenthesis`
    pub const ONIGERR_UNMATCHED_CLOSE_PARENTHESIS: i32 = -116;
    /// `end pattern with unmatched parenthesis`
    pub const ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS: i32 = -117;
    /// `end pattern in group`
    pub const ONIGERR_END_PATTERN_IN_GROUP: i32 = -118;
    /// `undefined group option`
    pub const ONIGERR_UNDEFINED_GROUP_OPTION: i32 = -119;
    /// `invalid group option`
    pub const ONIGERR_INVALID_GROUP_OPTION: i32 = -120;
    /// `invalid POSIX bracket type`
    pub const ONIGERR_INVALID_POSIX_BRACKET_TYPE: i32 = -121;
    /// `invalid pattern in look-behind`
    pub const ONIGERR_INVALID_LOOK_BEHIND_PATTERN: i32 = -122;
    /// `invalid repeat range {lower,upper}`
    pub const ONIGERR_INVALID_REPEAT_RANGE_PATTERN: i32 = -123;
    /// `too big number`
    pub const ONIGERR_TOO_BIG_NUMBER: i32 = -200;
    /// `too big number for repeat range`
    pub const ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE: i32 = -201;
    /// `upper is smaller than lower in repeat range`
    pub const ONIGERR_UPPER_SMALLER_THAN_LOWER_IN_REPEAT_RANGE: i32 = -202;
    /// `empty range in char class`
    pub const ONIGERR_EMPTY_RANGE_IN_CHAR_CLASS: i32 = -203;
    /// `mismatch multibyte code length in char-class range`
    pub const ONIGERR_MISMATCH_CODE_LENGTH_IN_CLASS_RANGE: i32 = -204;
    /// `too many multibyte code ranges are specified`
    pub const ONIGERR_TOO_MANY_MULTI_BYTE_RANGES: i32 = -205;
    /// `too short multibyte code string`
    pub const ONIGERR_TOO_SHORT_MULTI_BYTE_STRING: i32 = -206;
    /// `too big backref number`
    pub const ONIGERR_TOO_BIG_BACKREF_NUMBER: i32 = -207;
    /// `invalid backref number/name`
    pub const ONIGERR_INVALID_BACKREF: i32 = -208;
    /// `numbered backref/call is not allowed. (use name)`
    pub const ONIGERR_NUMBERED_BACKREF_OR_CALL_NOT_ALLOWED: i32 = -209;
    /// `too many captures`
    pub const ONIGERR_TOO_MANY_CAPTURES: i32 = -210;
    /// `too long wide-char value`
    pub const ONIGERR_TOO_LONG_WIDE_CHAR_VALUE: i32 = -212;
    /// `undefined operator`
    pub const ONIGERR_UNDEFINED_OPERATOR: i32 = -213;
    /// `group name is empty`
    pub const ONIGERR_EMPTY_GROUP_NAME: i32 = -214;
    /// `invalid group name <%n>`
    pub const ONIGERR_INVALID_GROUP_NAME: i32 = -215;
    /// `invalid char in group name <%n>`
    pub const ONIGERR_INVALID_CHAR_IN_GROUP_NAME: i32 = -216;
    /// `undefined name <%n> reference`
    pub const ONIGERR_UNDEFINED_NAME_REFERENCE: i32 = -217;
    /// `undefined group <%n> reference`
    pub const ONIGERR_UNDEFINED_GROUP_REFERENCE: i32 = -218;
    /// `multiplex defined name <%n>`
    pub const ONIGERR_MULTIPLEX_DEFINED_NAME: i32 = -219;
    /// `multiplex definition name <%n> call`
    pub const ONIGERR_MULTIPLEX_DEFINITION_NAME_CALL: i32 = -220;
    /// `never ending recursion`
    pub const ONIGERR_NEVER_ENDING_RECURSION: i32 = -221;
    /// `group number is too big for capture history`
    pub const ONIGERR_GROUP_NUMBER_OVER_FOR_CAPTURE_HISTORY: i32 = -222;
    /// `invalid character property name {%n}`
    pub const ONIGERR_INVALID_CHAR_PROPERTY_NAME: i32 = -223;
    /// `invalid if-else syntax`
    pub const ONIGERR_INVALID_IF_ELSE_SYNTAX: i32 = -224;
    /// `invalid absent group pattern`
    pub const ONIGERR_INVALID_ABSENT_GROUP_PATTERN: i32 = -225;
    /// `invalid absent group generator pattern`
    pub const ONIGERR_INVALID_ABSENT_GROUP_GENERATOR_PATTERN: i32 = -226;
    /// `invalid callout pattern`
    pub const ONIGERR_INVALID_CALLOUT_PATTERN: i32 = -227;
    /// `invalid callout name`
    pub const ONIGERR_INVALID_CALLOUT_NAME: i32 = -228;
    /// `undefined callout name`
    pub const ONIGERR_UNDEFINED_CALLOUT_NAME: i32 = -229;
    /// `invalid callout body`
    pub const ONIGERR_INVALID_CALLOUT_BODY: i32 = -230;
    /// `invalid callout tag name`
    pub const ONIGERR_INVALID_CALLOUT_TAG_NAME: i32 = -231;
    /// `invalid callout arg`
    pub const ONIGERR_INVALID_CALLOUT_ARG: i32 = -232;
    /// `invalid code point value`
    pub const ONIGERR_INVALID_CODE_POINT_VALUE: i32 = -400;
    /// The same code as [`ONIGERR_INVALID_CODE_POINT_VALUE`]: `invalid code point value`.
    pub const ONIGERR_INVALID_WIDE_CHAR_VALUE: i32 = -400;
    /// `too big wide-char value`
    pub const ONIGERR_TOO_BIG_WIDE_CHAR_VALUE: i32 = -401;
    /// `not supported encoding combination`
    pub const ONIGERR_NOT_SUPPORTED_ENCODING_COMBINATION: i32 = -402;
    /// `invalid combination of options`
    pub const ONIGERR_INVALID_COMBINATION_OF_OPTIONS: i32 = -403;
    /// `undefined error code`, as C words it.
    pub const ONIGERR_TOO_MANY_USER_DEFINED_OBJECTS: i32 = -404;
    /// `undefined error code`, as C words it.
    pub const ONIGERR_TOO_LONG_PROPERTY_NAME: i32 = -405;
    /// `very inefficient pattern`
    pub const ONIGERR_VERY_INEFFICIENT_PATTERN: i32 = -406;
    /// `library is not initialized`
    pub const ONIGERR_LIBRARY_IS_NOT_INITIALIZED: i32 = -500;
}
pub use codes::*;

/// The size of the buffer C callers give `onig_error_code_to_str`.
pub const ONIG_MAX_ERROR_MESSAGE_LEN: usize = 90;
/// The bytes of a name a message keeps room for.
const MAX_ERROR_PAR_LEN: usize = 30;
/// The maximum bytes of a quoted name copied before `...`.
pub(crate) const ERROR_PAR_INLINE_LEN: usize = MAX_ERROR_PAR_LEN - 3;

/// `OnigErrorInfo`: the name a message such as `undefined name <n> reference` quotes. The default
/// is the empty name, as C's null `par` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnigErrorInfo {
    pub enc: Encoding,
    pub par: Vec<u8>,
}

impl Default for OnigErrorInfo {
    fn default() -> Self {
        Self {
            enc: Encoding::Utf8,
            par: Vec::new(),
        }
    }
}

/// `ONIG_IS_PATTERN_ERROR`.
pub fn onig_is_pattern_error(code: i32) -> bool {
    code <= -100 && code > -1000
}

/// The message template of `code`; `%n` stands for the name.
pub fn onig_error_code_to_format(code: i32) -> &'static str {
    match code {
        ONIG_MISMATCH => "mismatch",
        ONIG_NO_SUPPORT_CONFIG => "no support in this configuration",
        ONIG_ABORT => "abort",
        ONIGERR_MEMORY => "fail to memory allocation",
        ONIGERR_MATCH_STACK_LIMIT_OVER => "match-stack limit over",
        ONIGERR_PARSE_DEPTH_LIMIT_OVER => "parse depth limit over",
        ONIGERR_RETRY_LIMIT_IN_MATCH_OVER => "retry-limit-in-match over",
        ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER => "retry-limit-in-search over",
        ONIGERR_SUBEXP_CALL_LIMIT_IN_SEARCH_OVER => "subexp-call-limit-in-search over",
        ONIGERR_TYPE_BUG => "undefined type (bug)",
        ONIGERR_PARSER_BUG => "internal parser error (bug)",
        ONIGERR_STACK_BUG => "stack error (bug)",
        ONIGERR_UNDEFINED_BYTECODE => "undefined bytecode (bug)",
        ONIGERR_UNEXPECTED_BYTECODE => "unexpected bytecode (bug)",
        ONIGERR_DEFAULT_ENCODING_IS_NOT_SET => "default multibyte-encoding is not set",
        ONIGERR_SPECIFIED_ENCODING_CANT_CONVERT_TO_WIDE_CHAR => {
            "can't convert to wide-char on specified multibyte-encoding"
        }
        ONIGERR_FAIL_TO_INITIALIZE => "fail to initialize",
        ONIGERR_INVALID_ARGUMENT => "invalid argument",
        ONIGERR_END_PATTERN_AT_LEFT_BRACE => "end pattern at left brace",
        ONIGERR_END_PATTERN_AT_LEFT_BRACKET => "end pattern at left bracket",
        ONIGERR_EMPTY_CHAR_CLASS => "empty char-class",
        ONIGERR_PREMATURE_END_OF_CHAR_CLASS => "premature end of char-class",
        ONIGERR_END_PATTERN_AT_ESCAPE => "end pattern at escape",
        ONIGERR_END_PATTERN_AT_META => "end pattern at meta",
        ONIGERR_END_PATTERN_AT_CONTROL => "end pattern at control",
        ONIGERR_META_CODE_SYNTAX => "invalid meta-code syntax",
        ONIGERR_CONTROL_CODE_SYNTAX => "invalid control-code syntax",
        ONIGERR_CHAR_CLASS_VALUE_AT_END_OF_RANGE => "char-class value at end of range",
        ONIGERR_CHAR_CLASS_VALUE_AT_START_OF_RANGE => "char-class value at start of range",
        ONIGERR_UNMATCHED_RANGE_SPECIFIER_IN_CHAR_CLASS => {
            "unmatched range specifier in char-class"
        }
        ONIGERR_TARGET_OF_REPEAT_OPERATOR_NOT_SPECIFIED => {
            "target of repeat operator is not specified"
        }
        ONIGERR_TARGET_OF_REPEAT_OPERATOR_INVALID => "target of repeat operator is invalid",
        ONIGERR_NESTED_REPEAT_OPERATOR => "nested repeat operator",
        ONIGERR_UNMATCHED_CLOSE_PARENTHESIS => "unmatched close parenthesis",
        ONIGERR_END_PATTERN_WITH_UNMATCHED_PARENTHESIS => "end pattern with unmatched parenthesis",
        ONIGERR_END_PATTERN_IN_GROUP => "end pattern in group",
        ONIGERR_UNDEFINED_GROUP_OPTION => "undefined group option",
        ONIGERR_INVALID_GROUP_OPTION => "invalid group option",
        ONIGERR_INVALID_POSIX_BRACKET_TYPE => "invalid POSIX bracket type",
        ONIGERR_INVALID_LOOK_BEHIND_PATTERN => "invalid pattern in look-behind",
        ONIGERR_INVALID_REPEAT_RANGE_PATTERN => "invalid repeat range {lower,upper}",
        ONIGERR_TOO_BIG_NUMBER => "too big number",
        ONIGERR_TOO_BIG_NUMBER_FOR_REPEAT_RANGE => "too big number for repeat range",
        ONIGERR_UPPER_SMALLER_THAN_LOWER_IN_REPEAT_RANGE => {
            "upper is smaller than lower in repeat range"
        }
        ONIGERR_EMPTY_RANGE_IN_CHAR_CLASS => "empty range in char class",
        ONIGERR_MISMATCH_CODE_LENGTH_IN_CLASS_RANGE => {
            "mismatch multibyte code length in char-class range"
        }
        ONIGERR_TOO_MANY_MULTI_BYTE_RANGES => "too many multibyte code ranges are specified",
        ONIGERR_TOO_SHORT_MULTI_BYTE_STRING => "too short multibyte code string",
        ONIGERR_TOO_BIG_BACKREF_NUMBER => "too big backref number",
        ONIGERR_INVALID_BACKREF => "invalid backref number/name",
        ONIGERR_NUMBERED_BACKREF_OR_CALL_NOT_ALLOWED => {
            "numbered backref/call is not allowed. (use name)"
        }
        ONIGERR_TOO_MANY_CAPTURES => "too many captures",
        ONIGERR_TOO_BIG_WIDE_CHAR_VALUE => "too big wide-char value",
        ONIGERR_TOO_LONG_WIDE_CHAR_VALUE => "too long wide-char value",
        ONIGERR_UNDEFINED_OPERATOR => "undefined operator",
        ONIGERR_INVALID_CODE_POINT_VALUE => "invalid code point value",
        ONIGERR_EMPTY_GROUP_NAME => "group name is empty",
        ONIGERR_INVALID_GROUP_NAME => "invalid group name <%n>",
        ONIGERR_INVALID_CHAR_IN_GROUP_NAME => "invalid char in group name <%n>",
        ONIGERR_UNDEFINED_NAME_REFERENCE => "undefined name <%n> reference",
        ONIGERR_UNDEFINED_GROUP_REFERENCE => "undefined group <%n> reference",
        ONIGERR_MULTIPLEX_DEFINED_NAME => "multiplex defined name <%n>",
        ONIGERR_MULTIPLEX_DEFINITION_NAME_CALL => "multiplex definition name <%n> call",
        ONIGERR_NEVER_ENDING_RECURSION => "never ending recursion",
        ONIGERR_GROUP_NUMBER_OVER_FOR_CAPTURE_HISTORY => {
            "group number is too big for capture history"
        }
        ONIGERR_INVALID_CHAR_PROPERTY_NAME => "invalid character property name {%n}",
        ONIGERR_INVALID_IF_ELSE_SYNTAX => "invalid if-else syntax",
        ONIGERR_INVALID_ABSENT_GROUP_PATTERN => "invalid absent group pattern",
        ONIGERR_INVALID_ABSENT_GROUP_GENERATOR_PATTERN => "invalid absent group generator pattern",
        ONIGERR_INVALID_CALLOUT_PATTERN => "invalid callout pattern",
        ONIGERR_INVALID_CALLOUT_NAME => "invalid callout name",
        ONIGERR_UNDEFINED_CALLOUT_NAME => "undefined callout name",
        ONIGERR_INVALID_CALLOUT_BODY => "invalid callout body",
        ONIGERR_INVALID_CALLOUT_TAG_NAME => "invalid callout tag name",
        ONIGERR_INVALID_CALLOUT_ARG => "invalid callout arg",
        ONIGERR_NOT_SUPPORTED_ENCODING_COMBINATION => "not supported encoding combination",
        ONIGERR_INVALID_COMBINATION_OF_OPTIONS => "invalid combination of options",
        ONIGERR_VERY_INEFFICIENT_PATTERN => "very inefficient pattern",
        ONIGERR_LIBRARY_IS_NOT_INITIALIZED => "library is not initialized",
        _ => "undefined error code",
    }
}

pub fn onig_is_error_code_needs_param(code: i32) -> bool {
    matches!(
        code,
        ONIGERR_UNDEFINED_NAME_REFERENCE
            | ONIGERR_UNDEFINED_GROUP_REFERENCE
            | ONIGERR_MULTIPLEX_DEFINED_NAME
            | ONIGERR_MULTIPLEX_DEFINITION_NAME_CALL
            | ONIGERR_INVALID_GROUP_NAME
            | ONIGERR_INVALID_CHAR_IN_GROUP_NAME
            | ONIGERR_INVALID_CHAR_PROPERTY_NAME
    )
}

/// Formats `code` with an inline/borrowed parameter `par` (already capped if `truncated` is true),
/// byte for byte as `onig_error_code_to_str` writes it. Returns an empty `Vec` if there is no
/// memory for it.
pub(crate) fn format_error_message(code: i32, par: &[u8], truncated: bool) -> Vec<u8> {
    let format = onig_error_code_to_format(code).as_bytes();
    let mut out = Vec::new();
    if !onig_is_error_code_needs_param(code) {
        if out.try_reserve_exact(format.len()).is_ok() {
            out.extend_from_slice(format);
        }
        return out;
    }
    // to_ascii, for an encoding whose minimum character length is one.
    let len = par.len().min(ERROR_PAR_INLINE_LEN);
    let ellip = truncated || len < par.len();

    if out.try_reserve_exact(ONIG_MAX_ERROR_MESSAGE_LEN).is_err() {
        return out;
    }
    let mut i = 0;
    while i < format.len() {
        if format[i] == b'%' {
            i += 1;
            if format.get(i) == Some(&b'n') {
                out.extend_from_slice(&par[..len]);
                if ellip {
                    out.extend_from_slice(b"...");
                }
                i += 1;
                continue;
            }
        }
        out.push(format[i]);
        i += 1;
    }
    out
}

/// Writes the `Display` form of `code` and `par` directly to `f`, replacing invalid UTF-8 bytes
/// with U+FFFD without allocating.
pub(crate) fn write_error_display(
    code: i32,
    par: &[u8],
    truncated: bool,
    f: &mut core::fmt::Formatter<'_>,
) -> core::fmt::Result {
    let format = onig_error_code_to_format(code);
    if let Some((before, after)) = format.split_once("%n") {
        f.write_str(before)?;
        let len = par.len().min(ERROR_PAR_INLINE_LEN);
        for chunk in par[..len].utf8_chunks() {
            f.write_str(chunk.valid())?;
            if !chunk.invalid().is_empty() {
                f.write_str("\u{fffd}")?;
            }
        }
        if truncated || len < par.len() {
            f.write_str("...")?;
        }
        f.write_str(after)
    } else {
        f.write_str(format)
    }
}

/// The message of `code`, byte for byte as `onig_error_code_to_str` writes it: a long name is cut
/// at 27 bytes, which may split a UTF-8 character, and marked with `...`. `einfo` is used only
/// by the codes that quote a name. The result may hold NUL bytes from the name. It is empty if there
/// is no memory for it.
pub fn onig_error_code_to_str(code: i32, einfo: Option<&OnigErrorInfo>) -> Vec<u8> {
    let par = einfo.map_or(&[][..], |e| &e.par[..]);
    format_error_message(code, par, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(code: i32, name: &[u8]) -> Vec<u8> {
        let info = OnigErrorInfo {
            enc: Encoding::Utf8,
            par: name.to_vec(),
        };
        onig_error_code_to_str(code, Some(&info))
    }

    #[test]
    fn plain_messages() {
        assert_eq!(
            onig_error_code_to_str(ONIGERR_EMPTY_CHAR_CLASS, None),
            b"empty char-class"
        );
        assert_eq!(
            onig_error_code_to_str(ONIGERR_TOO_LONG_PROPERTY_NAME, None),
            b"undefined error code"
        );
    }

    #[test]
    fn a_name_is_quoted_and_cut_by_bytes() {
        let code = ONIGERR_UNDEFINED_NAME_REFERENCE;
        assert_eq!(with(code, b"x"), b"undefined name <x> reference");
        assert_eq!(
            onig_error_code_to_str(code, None),
            b"undefined name <> reference"
        );
        let exact = [b'a'; 27];
        let mut want = b"undefined name <".to_vec();
        want.extend_from_slice(&exact);
        want.extend_from_slice(b"> reference");
        assert_eq!(with(code, &exact), want);

        // 26 bytes and a two-byte character: only its first byte fits.
        let mut name = [b'a'; 26].to_vec();
        name.extend_from_slice("\u{e9}z".as_bytes());
        let mut want = b"invalid character property name {".to_vec();
        want.extend_from_slice(&[b'a'; 26]);
        want.extend_from_slice(b"\xc3...}");
        assert_eq!(with(ONIGERR_INVALID_CHAR_PROPERTY_NAME, &name), want);
    }
}

//! `regsyntax.c` and the syntax bits of `oniguruma.h`. Only Perl_NG, the syntax jq uses, is here.

use crate::types::*;

// syntax (operators)
pub const ONIG_SYN_OP_VARIABLE_META_CHARACTERS: u32 = 1 << 0;
pub const ONIG_SYN_OP_DOT_ANYCHAR: u32 = 1 << 1;
pub const ONIG_SYN_OP_ASTERISK_ZERO_INF: u32 = 1 << 2;
pub const ONIG_SYN_OP_ESC_ASTERISK_ZERO_INF: u32 = 1 << 3;
pub const ONIG_SYN_OP_PLUS_ONE_INF: u32 = 1 << 4;
pub const ONIG_SYN_OP_ESC_PLUS_ONE_INF: u32 = 1 << 5;
pub const ONIG_SYN_OP_QMARK_ZERO_ONE: u32 = 1 << 6;
pub const ONIG_SYN_OP_ESC_QMARK_ZERO_ONE: u32 = 1 << 7;
pub const ONIG_SYN_OP_BRACE_INTERVAL: u32 = 1 << 8;
pub const ONIG_SYN_OP_ESC_BRACE_INTERVAL: u32 = 1 << 9;
pub const ONIG_SYN_OP_VBAR_ALT: u32 = 1 << 10;
pub const ONIG_SYN_OP_ESC_VBAR_ALT: u32 = 1 << 11;
pub const ONIG_SYN_OP_LPAREN_SUBEXP: u32 = 1 << 12;
pub const ONIG_SYN_OP_ESC_LPAREN_SUBEXP: u32 = 1 << 13;
pub const ONIG_SYN_OP_ESC_AZ_BUF_ANCHOR: u32 = 1 << 14;
pub const ONIG_SYN_OP_ESC_CAPITAL_G_BEGIN_ANCHOR: u32 = 1 << 15;
pub const ONIG_SYN_OP_DECIMAL_BACKREF: u32 = 1 << 16;
pub const ONIG_SYN_OP_BRACKET_CC: u32 = 1 << 17;
pub const ONIG_SYN_OP_ESC_W_WORD: u32 = 1 << 18;
pub const ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END: u32 = 1 << 19;
pub const ONIG_SYN_OP_ESC_B_WORD_BOUND: u32 = 1 << 20;
pub const ONIG_SYN_OP_ESC_S_WHITE_SPACE: u32 = 1 << 21;
pub const ONIG_SYN_OP_ESC_D_DIGIT: u32 = 1 << 22;
pub const ONIG_SYN_OP_LINE_ANCHOR: u32 = 1 << 23;
pub const ONIG_SYN_OP_POSIX_BRACKET: u32 = 1 << 24;
pub const ONIG_SYN_OP_QMARK_NON_GREEDY: u32 = 1 << 25;
pub const ONIG_SYN_OP_ESC_CONTROL_CHARS: u32 = 1 << 26;
pub const ONIG_SYN_OP_ESC_C_CONTROL: u32 = 1 << 27;
pub const ONIG_SYN_OP_ESC_OCTAL3: u32 = 1 << 28;
pub const ONIG_SYN_OP_ESC_X_HEX2: u32 = 1 << 29;
pub const ONIG_SYN_OP_ESC_X_BRACE_HEX8: u32 = 1 << 30;
pub const ONIG_SYN_OP_ESC_O_BRACE_OCTAL: u32 = 1 << 31;

// syntax (operators, second set)
pub const ONIG_SYN_OP2_ESC_CAPITAL_Q_QUOTE: u32 = 1 << 0;
pub const ONIG_SYN_OP2_QMARK_GROUP_EFFECT: u32 = 1 << 1;
pub const ONIG_SYN_OP2_OPTION_PERL: u32 = 1 << 2;
pub const ONIG_SYN_OP2_OPTION_RUBY: u32 = 1 << 3;
pub const ONIG_SYN_OP2_PLUS_POSSESSIVE_REPEAT: u32 = 1 << 4;
pub const ONIG_SYN_OP2_PLUS_POSSESSIVE_INTERVAL: u32 = 1 << 5;
pub const ONIG_SYN_OP2_CCLASS_SET_OP: u32 = 1 << 6;
pub const ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP: u32 = 1 << 7;
pub const ONIG_SYN_OP2_ESC_K_NAMED_BACKREF: u32 = 1 << 8;
pub const ONIG_SYN_OP2_ESC_G_SUBEXP_CALL: u32 = 1 << 9;
pub const ONIG_SYN_OP2_ATMARK_CAPTURE_HISTORY: u32 = 1 << 10;
pub const ONIG_SYN_OP2_ESC_CAPITAL_C_BAR_CONTROL: u32 = 1 << 11;
pub const ONIG_SYN_OP2_ESC_CAPITAL_M_BAR_META: u32 = 1 << 12;
pub const ONIG_SYN_OP2_ESC_V_VTAB: u32 = 1 << 13;
pub const ONIG_SYN_OP2_ESC_U_HEX4: u32 = 1 << 14;
pub const ONIG_SYN_OP2_ESC_GNU_BUF_ANCHOR: u32 = 1 << 15;
pub const ONIG_SYN_OP2_ESC_P_BRACE_CHAR_PROPERTY: u32 = 1 << 16;
pub const ONIG_SYN_OP2_ESC_P_BRACE_CIRCUMFLEX_NOT: u32 = 1 << 17;
pub const ONIG_SYN_OP2_ESC_H_XDIGIT: u32 = 1 << 19;
pub const ONIG_SYN_OP2_INEFFECTIVE_ESCAPE: u32 = 1 << 20;
pub const ONIG_SYN_OP2_QMARK_LPAREN_IF_ELSE: u32 = 1 << 21;
pub const ONIG_SYN_OP2_ESC_CAPITAL_K_KEEP: u32 = 1 << 22;
pub const ONIG_SYN_OP2_ESC_CAPITAL_R_GENERAL_NEWLINE: u32 = 1 << 23;
pub const ONIG_SYN_OP2_ESC_CAPITAL_N_O_SUPER_DOT: u32 = 1 << 24;
pub const ONIG_SYN_OP2_QMARK_TILDE_ABSENT_GROUP: u32 = 1 << 25;
pub const ONIG_SYN_OP2_ESC_X_Y_GRAPHEME_CLUSTER: u32 = 1 << 26;
pub const ONIG_SYN_OP2_ESC_X_Y_TEXT_SEGMENT: u32 = 1 << 26;
pub const ONIG_SYN_OP2_QMARK_PERL_SUBEXP_CALL: u32 = 1 << 27;
pub const ONIG_SYN_OP2_QMARK_BRACE_CALLOUT_CONTENTS: u32 = 1 << 28;
pub const ONIG_SYN_OP2_ASTERISK_CALLOUT_NAME: u32 = 1 << 29;
pub const ONIG_SYN_OP2_OPTION_ONIGURUMA: u32 = 1 << 30;
pub const ONIG_SYN_OP2_QMARK_CAPITAL_P_NAME: u32 = 1 << 31;

// syntax (behaviour)
pub const ONIG_SYN_CONTEXT_INDEP_ANCHORS: u32 = 1 << 31;
pub const ONIG_SYN_CONTEXT_INDEP_REPEAT_OPS: u32 = 1 << 0;
pub const ONIG_SYN_CONTEXT_INVALID_REPEAT_OPS: u32 = 1 << 1;
pub const ONIG_SYN_ALLOW_UNMATCHED_CLOSE_SUBEXP: u32 = 1 << 2;
pub const ONIG_SYN_ALLOW_INVALID_INTERVAL: u32 = 1 << 3;
pub const ONIG_SYN_ALLOW_INTERVAL_LOW_ABBREV: u32 = 1 << 4;
pub const ONIG_SYN_STRICT_CHECK_BACKREF: u32 = 1 << 5;
pub const ONIG_SYN_DIFFERENT_LEN_ALT_LOOK_BEHIND: u32 = 1 << 6;
pub const ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP: u32 = 1 << 7;
pub const ONIG_SYN_ALLOW_MULTIPLEX_DEFINITION_NAME: u32 = 1 << 8;
pub const ONIG_SYN_FIXED_INTERVAL_IS_GREEDY_ONLY: u32 = 1 << 9;
pub const ONIG_SYN_ISOLATED_OPTION_CONTINUE_BRANCH: u32 = 1 << 10;
pub const ONIG_SYN_VARIABLE_LEN_LOOK_BEHIND: u32 = 1 << 11;
pub const ONIG_SYN_PYTHON: u32 = 1 << 12;
pub const ONIG_SYN_WHOLE_OPTIONS: u32 = 1 << 13;
pub const ONIG_SYN_BRE_ANCHOR_AT_EDGE_OF_SUBEXP: u32 = 1 << 14;
pub const ONIG_SYN_NOT_NEWLINE_IN_NEGATIVE_CC: u32 = 1 << 20;
pub const ONIG_SYN_BACKSLASH_ESCAPE_IN_CC: u32 = 1 << 21;
pub const ONIG_SYN_ALLOW_EMPTY_RANGE_IN_CC: u32 = 1 << 22;
pub const ONIG_SYN_ALLOW_DOUBLE_RANGE_OP_IN_CC: u32 = 1 << 23;
pub const ONIG_SYN_ALLOW_INVALID_CODE_END_OF_RANGE_IN_CC: u32 = 1 << 26;
pub const ONIG_SYN_WARN_CC_OP_NOT_ESCAPED: u32 = 1 << 24;
pub const ONIG_SYN_WARN_REDUNDANT_NESTED_REPEAT: u32 = 1 << 25;

pub const ONIG_INEFFECTIVE_META_CHAR: OnigCodePoint = 0;

/// `OnigMetaCharTableType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnigMetaCharTableType {
    pub esc: OnigCodePoint,
    pub anychar: OnigCodePoint,
    pub anytime: OnigCodePoint,
    pub zero_or_one_time: OnigCodePoint,
    pub one_or_more_time: OnigCodePoint,
    pub anychar_anytime: OnigCodePoint,
}

/// `OnigSyntaxType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnigSyntaxType {
    pub op: u32,
    pub op2: u32,
    pub behavior: u32,
    /// Default options.
    pub options: OnigOptionType,
    pub meta_char_table: OnigMetaCharTableType,
}

impl OnigSyntaxType {
    /// `IS_SYNTAX_OP`.
    pub fn is_op(&self, flag: u32) -> bool {
        self.op & flag != 0
    }

    /// `IS_SYNTAX_OP2`.
    pub fn is_op2(&self, flag: u32) -> bool {
        self.op2 & flag != 0
    }

    /// `IS_SYNTAX_BV`.
    pub fn is_behavior(&self, flag: u32) -> bool {
        self.behavior & flag != 0
    }

    /// `IS_MC_ESC_CODE`.
    pub fn is_mc_esc_code(&self, code: OnigCodePoint) -> bool {
        code == self.meta_char_table.esc && !self.is_op2(ONIG_SYN_OP2_INEFFECTIVE_ESCAPE)
    }
}

pub const SYN_GNU_REGEX_OP: u32 = ONIG_SYN_OP_DOT_ANYCHAR
    | ONIG_SYN_OP_BRACKET_CC
    | ONIG_SYN_OP_POSIX_BRACKET
    | ONIG_SYN_OP_DECIMAL_BACKREF
    | ONIG_SYN_OP_BRACE_INTERVAL
    | ONIG_SYN_OP_LPAREN_SUBEXP
    | ONIG_SYN_OP_VBAR_ALT
    | ONIG_SYN_OP_ASTERISK_ZERO_INF
    | ONIG_SYN_OP_PLUS_ONE_INF
    | ONIG_SYN_OP_QMARK_ZERO_ONE
    | ONIG_SYN_OP_ESC_AZ_BUF_ANCHOR
    | ONIG_SYN_OP_ESC_CAPITAL_G_BEGIN_ANCHOR
    | ONIG_SYN_OP_ESC_W_WORD
    | ONIG_SYN_OP_ESC_B_WORD_BOUND
    | ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END
    | ONIG_SYN_OP_ESC_S_WHITE_SPACE
    | ONIG_SYN_OP_ESC_D_DIGIT
    | ONIG_SYN_OP_LINE_ANCHOR;

pub const SYN_GNU_REGEX_BV: u32 = ONIG_SYN_CONTEXT_INDEP_ANCHORS
    | ONIG_SYN_CONTEXT_INDEP_REPEAT_OPS
    | ONIG_SYN_CONTEXT_INVALID_REPEAT_OPS
    | ONIG_SYN_ALLOW_INVALID_INTERVAL
    | ONIG_SYN_BACKSLASH_ESCAPE_IN_CC
    | ONIG_SYN_ALLOW_DOUBLE_RANGE_OP_IN_CC;

/// Perl + named group.
pub static ONIG_SYNTAX_PERL_NG: OnigSyntaxType = OnigSyntaxType {
    op: (SYN_GNU_REGEX_OP
        | ONIG_SYN_OP_QMARK_NON_GREEDY
        | ONIG_SYN_OP_ESC_OCTAL3
        | ONIG_SYN_OP_ESC_X_HEX2
        | ONIG_SYN_OP_ESC_X_BRACE_HEX8
        | ONIG_SYN_OP_ESC_O_BRACE_OCTAL
        | ONIG_SYN_OP_ESC_CONTROL_CHARS
        | ONIG_SYN_OP_ESC_C_CONTROL)
        & !ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END,
    op2: ONIG_SYN_OP2_ESC_CAPITAL_Q_QUOTE
        | ONIG_SYN_OP2_QMARK_GROUP_EFFECT
        | ONIG_SYN_OP2_OPTION_PERL
        | ONIG_SYN_OP2_PLUS_POSSESSIVE_REPEAT
        | ONIG_SYN_OP2_PLUS_POSSESSIVE_INTERVAL
        | ONIG_SYN_OP2_QMARK_LPAREN_IF_ELSE
        | ONIG_SYN_OP2_QMARK_TILDE_ABSENT_GROUP
        | ONIG_SYN_OP2_QMARK_BRACE_CALLOUT_CONTENTS
        | ONIG_SYN_OP2_ASTERISK_CALLOUT_NAME
        | ONIG_SYN_OP2_ESC_X_Y_TEXT_SEGMENT
        | ONIG_SYN_OP2_ESC_P_BRACE_CHAR_PROPERTY
        | ONIG_SYN_OP2_ESC_P_BRACE_CIRCUMFLEX_NOT
        | ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP
        | ONIG_SYN_OP2_ESC_K_NAMED_BACKREF
        | ONIG_SYN_OP2_ESC_G_SUBEXP_CALL
        | ONIG_SYN_OP2_ESC_CAPITAL_K_KEEP
        | ONIG_SYN_OP2_ESC_CAPITAL_R_GENERAL_NEWLINE
        | ONIG_SYN_OP2_ESC_CAPITAL_N_O_SUPER_DOT
        | ONIG_SYN_OP2_QMARK_PERL_SUBEXP_CALL,
    behavior: SYN_GNU_REGEX_BV
        | ONIG_SYN_ISOLATED_OPTION_CONTINUE_BRANCH
        | ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP
        | ONIG_SYN_ALLOW_MULTIPLEX_DEFINITION_NAME,
    options: ONIG_OPTION_SINGLELINE,
    meta_char_table: OnigMetaCharTableType {
        esc: b'\\' as OnigCodePoint,
        anychar: ONIG_INEFFECTIVE_META_CHAR,
        anytime: ONIG_INEFFECTIVE_META_CHAR,
        zero_or_one_time: ONIG_INEFFECTIVE_META_CHAR,
        one_or_more_time: ONIG_INEFFECTIVE_META_CHAR,
        anychar_anytime: ONIG_INEFFECTIVE_META_CHAR,
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perl_ng_has_the_bits_the_c_library_builds() {
        let s = &ONIG_SYNTAX_PERL_NG;
        assert!(s.is_op2(ONIG_SYN_OP2_QMARK_LT_NAMED_GROUP));
        assert!(!s.is_op(ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END));
        assert!(s.is_behavior(ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP));
        assert!(s.is_mc_esc_code(u32::from(b'\\')));
        assert_eq!(s.options, ONIG_OPTION_SINGLELINE);
    }
}

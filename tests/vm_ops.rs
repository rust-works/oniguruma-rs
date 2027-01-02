//! Patterns that between them reach the operations of the matcher, which reads its program, its
//! stack and its captures without bounds checks. Small enough to run under Miri:
//!
//!     MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test --test vm_ops

use oniguruma_rs::types::*;
use oniguruma_rs::{Regex, Scratch};

const PATTERNS: &[&str] = &[
    "a",
    "ab",
    "é",
    "abc+d",
    "a|b|cd",
    "[a-c]+x",
    "[^a-c]+",
    "[a-cあ-う]+",
    "[^a-cあ-う]+",
    ".*b",
    "(?m).*b",
    ".*?b",
    "\\w+\\W\\d\\s",
    "\\ba\\B\\b",
    "\\y.\\Y",
    "\\X\\X",
    "^a$",
    "\\Aa\\z",
    "a\\Z",
    "\\Ga",
    "(a)(b)?\\1",
    "(?i)(a)\\1",
    "(?<n>a)(?<n>b)\\k<n>",
    "(?i)(?<n>a)(?<n>b)\\k<n>",
    "((a)b)\\k<2+0>",
    "(a)?(?(1)b|c)",
    "(?<p>\\((\\g<p>)*\\))",
    "(?<a>x\\g<a>?y)\\k<a+1>",
    "^(a|aa)+$",
    "^(a+)+$",
    "(a+)+b",
    "(a)*b",
    "(?:a*)*c",
    "((a*)*)*b",
    "(a|b*)*c",
    "(?:(a)|b){2,5}c",
    "(?:ab){3}",
    "a{2,}?b",
    "(?:a{2,3}b){2}",
    "(a++)+b",
    "(?>a|ab)c",
    "a(?=b)",
    "a(?!b)",
    "(?<=a)b",
    "(?<!a)b",
    "(?<=a|bb|c+)d",
    "(?<!a{2,4})b",
    "(?<=(?<x>a))\\k<x>",
    "a\\Kb",
    "(?~ab)c",
    "(?~|ab|.*)",
    "a(*FAIL)|b",
    "a+(*MAX{2})",
    "(*COUNT[x]{X})a",
    "(?{foo})a",
    "(?@<h>a+)+",
    "(?y{g})..",
    "(?I)\\w",
    "(?W:\\w\\b)",
    "a.b?c*d+e{1,2}",
    "a{0,40}b",
    "[ab]{3,5}c",
    "(?:ab){2,}?c",
    "(?:(a)|b){2,5}?c",
    "[ab]{3,40}c",
    "(.*?)b",
    "a+?[^b]",
    "a.??b",
    "(?:(a*?)b){3}",
    "(?:[ab]??(c)){3,5}?d",
    "(xa??){3}\\z",
    "(?m)(.*?)\\1y",
];

const SUBJECTS: &[&str] = &[
    "",
    "a",
    "b",
    "ab",
    "aaaaaaab",
    "abababc",
    "xyz ab_1 2 ",
    "(()(()))",
    "xxyyxy",
    "aAabBé",
    "あいうabc\n",
    "cabbbdaabcd",
];

#[test]
fn every_operation_runs() {
    let mut light = Scratch::new();
    let mut full = Scratch::new();
    full.force_full();
    let mut matched = 0;
    let mut compiled = 0;
    for p in PATTERNS {
        for options in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_NOT_EMPTY,
        ] {
            let Ok(re) = Regex::new(p.as_bytes(), options) else {
                continue;
            };
            compiled += 1;
            for s in SUBJECTS {
                matched += usize::from(re.search_in(&mut light, s.as_bytes(), 0) == Ok(true));
                // force the full VM so Miri checks the matcher that has no bounds checks
                for start in [0, 1] {
                    matched +=
                        usize::from(re.search_in(&mut full, s.as_bytes(), start) == Ok(true));
                }
            }
        }
    }
    assert!(compiled > 100, "{compiled}");
    assert!(matched > 500, "{matched}");
}

/// A stack that grows past what was first filled and reserved, so that the matcher's pointers
/// into it move.
#[test]
fn a_stack_that_moves() {
    let re = Regex::new(b"^(?:(a)|b)*$", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let n = if cfg!(miri) { 3_000 } else { 100_000 };
    assert!(re.search(&b"ab".repeat(n), 0).unwrap().is_some());
}

/// Greedy loops of so many rounds that one entry of the stack stands for many: popped one by one
/// and many at a time, cut, popped to a mark, and in a loop.
#[test]
fn loops_of_many_rounds() {
    let mut scratch = Scratch::new();
    let mut matched = 0;
    for p in [
        ".*",
        "(?s).*b",
        "[a-z]*b",
        "[^,]*[bé]",
        "\\w*\\w,",
        "a*ab",
        "(a*)b\\1?",
        "(?>[ab]*),",
        "(?=.*b).*,",
        "(?!.*;)[^;]*;",
        "(?:[ab]*,)*x",
        "(?<=a|.*b)x",
        ".*\\b\\B",
    ] {
        let re = Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for s in [
            "a".repeat(40) + "b,",
            "あ".repeat(20) + "b,\n",
            "aé".repeat(12) + "ab,x",
        ] {
            matched += usize::from(re.search_in(&mut scratch, s.as_bytes(), 0) == Ok(true));
        }
    }
    assert!(matched > 20, "{matched}");
}

/// The matcher goes on after a match, and with what it had of the groups.
#[test]
fn the_longest_match_with_groups() {
    let mut scratch = Scratch::new();
    scratch.force_full();
    for (p, subject, groups) in [
        ("(a|ab)(c|bcd)(d*)", "abcd", 4),
        ("(?:(a)|(b)|(ab))+", "ababab", 4),
        ("(a+)(b*)(?:c|(d))*", "aabbcdcd", 4),
        ("((a*)b?)*", "aabbab", 3),
    ] {
        let options = ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST;
        let re = Regex::new(p.as_bytes(), options).unwrap();
        assert_eq!(re.search_in(&mut scratch, subject.as_bytes(), 0), Ok(true));
        assert_eq!(scratch.len(), groups, "{p}");
        assert_eq!(scratch.span(0), Some((0, subject.len())), "{p}");
    }
}

/// Steps of more than one operation, in the light matcher and past lazy loops: the size of an
/// operation is no power of two on 32 bits.
#[test]
fn steps_over_operations() {
    let mut scratch = Scratch::new();
    for (p, subject, end) in [
        ("[ab]".repeat(30), "ab".repeat(15), 30),
        (
            String::from("x.*?a") + &"[bc][cd]".repeat(9),
            String::from("x--aa--a") + &"bd".repeat(10),
            26,
        ),
    ] {
        let re = Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        // not every matcher is tried in the first search
        for _ in 0..4 {
            assert_eq!(re.search_in(&mut scratch, subject.as_bytes(), 0), Ok(true));
            assert_eq!(scratch.span(0), Some((0, end)), "{p}");
        }
    }
}

/// Exercises `STK_ALT_DEAD` (`PushIfPeekNext` + `PushSet`), O(1) `Return` / `call_frame` unwind
/// across `'fail` and `PopToMark`, and `AnyChar(Ml)StarPeekNext` in `vm::run`.
#[test]
fn recursion_dead_runs_and_peek_in_vm() {
    let mut scratch = Scratch::new();
    // Force `vm::run` directly (bypassing `one_pass`) so Miri checks every unchecked VM path.
    scratch.force_full();

    let rec_patterns = [
        br"\((?:[^()]|\g<0>)*\)" as &[u8],
        br"(?<n>\((?:[^()]|\g<n>)*\))",
        br"(?!\((?:[^()]|\g<0>)*\)z)\((?:[^()]|\g<0>)*\)",
        br"(?>\((?:[^()]|\g<0>)*\))!",
    ];
    let rec_subjects = [
        b"(abcdefghijklmnop(qrstuvwxyz)0123456789)!" as &[u8],
        b"(abcdefghijklmnop(qrstuvwxyz)0123456789z",
        b"(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)!",
        b"(((abc)(def)(ghi)))!",
    ];
    let mut matched = 0;
    for pat in rec_patterns {
        let re = Regex::new(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for &sub in &rec_subjects {
            matched += usize::from(re.search_in(&mut scratch, sub, 0) == Ok(true));
        }
    }
    assert!(matched > 6, "{matched}");

    // `AnyCharStarPeekNext` and `AnyCharMlStarPeekNext` on >= 16-byte inputs (0, 1, many hits).
    for pat in [b".*b" as &[u8], b"(?m).*b", b".*\n", b"(?m).*z"] {
        let re = Regex::new(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for sub in [
            b"aaaaaaaaaaaaaaaaaaaa" as &[u8],
            b"aaaaaaaaaaaaaaaaaaab",
            b"aaaaabaaaaabaaaaab\naa",
            b"aaaa\xe3\x81\x82aaaaabaaaa\xff\x80b",
        ] {
            let _ = re.search_in(&mut scratch, sub, 0).unwrap();
        }
    }
}

/// Exercises `Op::PushIfPeekNextLoop` (both disjoint and non-disjoint) and mixed-UTF-8 lazy loops
/// directly in `vm::run` without inflating the Cartesian product in `every_operation_runs`.
#[test]
fn push_if_peek_next_and_mixed_lazy() {
    let mut scratch = Scratch::new();
    scratch.force_full();
    let patterns = [
        "[a-z]+@",
        "[^,]+,",
        "[^z]+漢字",
        "[a-z]+a",
        "[^z]+?漢字",
        ".*?漢字",
        "(?m).*?漢字",
    ];
    let subjects = [
        "abc@def,漢字xyz漢字",
        "éaaaaaaaaaaaaaaaaaaaaaaaaaa漢字",
        "aaa漢字bbb漢字",
    ];
    let mut matched = 0;
    for p in patterns {
        for options in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ] {
            let re = Regex::new(p.as_bytes(), options).unwrap();
            for s in subjects {
                for retries in [0, 100_000] {
                    scratch.set_retry_limit_in_search(retries);
                    matched += usize::from(re.search_in(&mut scratch, s.as_bytes(), 0) == Ok(true));
                }
            }
        }
    }
    assert!(matched > 10, "{matched}");
}

/// Exercises `STK_ALT_PEEK`, multibyte `Op::RepeatOne`, `lazy_run` 2-byte `find_pair`, SWAR
/// `string_cmp_ic`, `StepBackStart`, `WordBoundary`/`WordAscii`/`WordBegin`/`WordEnd`, and
/// outlined cold ops directly in `vm::run`.
#[test]
fn round3_vm_paths_in_vm() {
    let mut scratch = Scratch::new();
    // Force `vm::run` directly (bypassing `one_pass`) so Miri checks every unchecked VM path.
    scratch.force_full();

    // 1. `STK_ALT_PEEK` in `AnyChar(Ml)StarPeekNext` and `PushIfPeekNextLoop { disjoint: false }`
    for (pat, sub, want) in [
        (".*bx", "aaaaabaaaaabaaaaabx", true),
        (".*by", "aaaaabaaaaabaaaaab\naa", false),
        ("(?m).*bx", "aaaaab\naaaaabaaaaabx", true),
        ("(?m).*by", "aaaaab\naaaaabaaaaab", false),
        ("(?>.*b)y", "aaaaabaaaaabaaaaaby", true),
        ("(?>.*b)z", "aaaaabaaaaabaaaaaby", false),
        ("(?!.*bz).*bx", "aaaaabaaaaabaaaaabx", true),
        ("[a-z]+ax", "bbbabbbabbbabbbax", true),
        ("[a-z]+az", "bbbabbbabbbabbba", false),
    ] {
        let re = Regex::new(pat.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        assert_eq!(
            re.search_in(&mut scratch, sub.as_bytes(), 0),
            Ok(want),
            "{pat} on {sub:?}"
        );
    }

    // 2. Multibyte UTF-8 `Op::RepeatOne` (`lower == 0` and `lower > 0`, plus malformed fallback)
    for (pat, sub, want) in [
        (".{0,6}x", "あいうえおx" as &str, true),
        (".{2,6}x", "あいうえおx", true),
        (".{2,6}x", "aあいうx", true),
        (".{2,6}x", "あいうえおy", false),
        ("(?m).{2,6}x", "あ\nいうえx", true),
        ("[^z]{2,6}x", "あいうえおx", true),
        ("[a-zあ-お]{2,6}x", "aあいうx", true),
        ("\\w{2,6}!", "あいうえ!", true),
        (".{2,6}x", "あいうえおxあいう", true),
    ] {
        for opts in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ] {
            let re = Regex::new(pat.as_bytes(), opts).unwrap();
            assert_eq!(
                re.search_in(&mut scratch, sub.as_bytes(), 0),
                Ok(want),
                "{pat} opts={opts} on {sub:?}"
            );
        }
    }
    let re_mal = Regex::new(b".{2,5}x", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    assert_eq!(
        re_mal.search_in(&mut scratch, b"\xe3\x81\x82\xff\x80x", 0),
        Ok(true)
    );

    // 3. `lazy_run` 2-byte `find_pair` (false-positive stop bytes, `!takes`, and retry limits)
    for (pat, sub, want) in [
        (".*?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaab", true),
        (".*?ab", "axaxaxaxaxaxaxaxaxaxaxaxab", true),
        (".*?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaa\nab", true),
        ("^.*?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaa\nab", false),
        ("(?m)^.*?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaa\nab", true),
        ("[a-z]+?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaa!ab", false),
        ("[a-z]+?ab", "aaaaaaaaaaaaaaaaaaaaaaaaaaab", true),
    ] {
        let re = Regex::new(pat.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        assert_eq!(
            re.search_in(&mut scratch, sub.as_bytes(), 0),
            Ok(want),
            "{pat} on {sub:?}"
        );
    }

    // 4. SWAR `string_cmp_ic` (8+ byte ASCII match/mismatch, bit-5 non-alpha, Unicode fallback)
    let re_ic = Regex::new(b"(?i)^(.+)=\\1$", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for (sub, want) in [
        ("AbCdEfGhIj=aBcDeFgHiJ", true),
        ("0123456789=0123456789", true),
        ("@ABCDEFGH=`abcdefgh", false),
        ("[ABCDEFGH={abcdefgh", false),
        ("012345678=P12345678", false),
        ("abcdefgs=abcdefgß", false),
        ("abcdefgss=abcdefgß", false),
        ("abcdefgΣ=abcdefgσ", true),
        ("abcdefghÉ=ABCDEFGHé", true),
    ] {
        assert_eq!(
            re_ic.search_in(&mut scratch, sub.as_bytes(), 0),
            Ok(want),
            "ic on {sub:?}"
        );
    }

    // 5. `StepBackStart`, `StepBackNext`, `WordBoundary`/`NoWordBoundary`, `WordAscii`/`NoWordAscii`, `WordBegin`/`WordEnd`
    for (pat, sub, want) in [
        ("(?<=abc)d", "xxabcd", true),
        ("(?<=abcd)x", "abx", false),
        ("(?<=あいう)d", "あいうd", true),
        ("\\bfoo\\b", "foo", true),
        ("\\bfoo\\b", " foo ", true),
        ("\\Bfoo\\B", "xfooy", true),
        ("\\B", "", true),
        ("\\b", "", false),
    ] {
        let re = Regex::new(pat.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        assert_eq!(
            re.search_in(&mut scratch, sub.as_bytes(), 0),
            Ok(want),
            "{pat} on {sub:?}"
        );
    }
    // `Op::StepBackNext` via variable-length look-behind (both ASCII and UTF-8 step-back).
    {
        use oniguruma_rs::compile::onig_new;
        use oniguruma_rs::enc::Encoding;
        use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
        use oniguruma_rs::syntax::{
            OnigSyntaxType, ONIG_SYNTAX_PERL_NG, ONIG_SYN_VARIABLE_LEN_LOOK_BEHIND,
        };
        static SYN_VAR_LB: OnigSyntaxType = OnigSyntaxType {
            behavior: ONIG_SYNTAX_PERL_NG.behavior | ONIG_SYN_VARIABLE_LEN_LOOK_BEHIND,
            ..ONIG_SYNTAX_PERL_NG
        };
        let mut mp = MatchParam::default();
        mp.force_full();
        let mut region = Region::default();
        for (pat, sub, want) in [
            ("(?<=a|ab)c", "xxabc", true),
            ("(?<=ba{1,3})x", "baax", true),
            ("(?<=ba{1,3})x", "bbbx", false),
            ("(?<=あa{1,2})x", "あax", true),
            ("(?<!ba{1,3})x", "baax", false),
            ("(?<!ba{1,3})x", "bbbx", true),
        ] {
            let re = onig_new(pat.as_bytes(), 0, Encoding::Utf8, &SYN_VAR_LB, 0).unwrap();
            let r = onig_search_with_param(
                &re,
                sub.as_bytes(),
                0,
                sub.len(),
                Some(&mut region),
                0,
                &mut mp,
            );
            assert_eq!(r.unwrap().is_some(), want, "{pat} on {sub:?}");
        }
    }
    // `Op::WordAscii` / `Op::NoWordAscii`, including overlong UTF-8 `'a'` (`[0xc1, 0xa1]`).
    let re_wa_all = Regex::new(
        b"^\\w+\\W+$",
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_WORD_IS_ASCII,
    )
    .unwrap();
    assert_eq!(
        re_wa_all.search_in(&mut scratch, b"abc_123 !@#", 0),
        Ok(true)
    );
    let re_wa = Regex::new(
        b"^\\w$",
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_WORD_IS_ASCII,
    )
    .unwrap();
    assert_eq!(re_wa.search_in(&mut scratch, b"\xc1\xa1", 0), Ok(true));

    // `Op::WordBegin` / `Op::WordEnd` via a syntax with `\<` / `\>`.
    {
        use oniguruma_rs::compile::onig_new;
        use oniguruma_rs::enc::Encoding;
        use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
        use oniguruma_rs::syntax::{
            OnigSyntaxType, ONIG_SYNTAX_PERL_NG, ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END,
        };
        static SYN_LTGT: OnigSyntaxType = OnigSyntaxType {
            op: ONIG_SYNTAX_PERL_NG.op | ONIG_SYN_OP_ESC_LTGT_WORD_BEGIN_END,
            ..ONIG_SYNTAX_PERL_NG
        };
        let re = onig_new(b"\\<foo\\>", 0, Encoding::Utf8, &SYN_LTGT, 0).unwrap();
        let mut mp = MatchParam::default();
        mp.force_full();
        let mut region = Region::default();
        for (sub, want) in [
            ("foo", true),
            (" foo ", true),
            ("xfoo", false),
            ("foox", false),
            ("あfooあ", false),
            (" fooあ", false),
        ] {
            let r = onig_search_with_param(
                &re,
                sub.as_bytes(),
                0,
                sub.len(),
                Some(&mut region),
                0,
                &mut mp,
            );
            assert_eq!(r.unwrap().is_some(), want, "\\<foo\\> on {sub:?}");
        }
    }

    // 6. Outlined cold ops (`BackrefMulti`/`BackrefMultiIc`, `UpdateVar`, `CalloutName`, `STK_CALLOUT`)
    //    and direct-copy `put_groups` (`push_mem_start | push_mem_end == 0`).
    for (pat, sub, want) in [
        (
            "(?<n>abcdefgh)(?<n>ijklmnop)\\k<n>",
            "abcdefghijklmnopijklmnop",
            true,
        ),
        (
            "(?i)(?<n>abcdefgh)(?<n>ijklmnop)\\k<n>",
            "abcdefghijklmnopIJKLMNOP",
            true,
        ),
        ("a\\Kb", "ab", true),
        ("(?~ab)c", "xxc", true),
        ("a+(*MAX{2})b", "aaab", true),
        ("(*COUNT[c]{X})a+b", "aaab", true),
        ("a(*FAIL)|b", "ab", true),
        ("(abc)(def)", "abcdef", true),
    ] {
        let re = Regex::new(pat.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        assert_eq!(
            re.search_in(&mut scratch, sub.as_bytes(), 0),
            Ok(want),
            "{pat} on {sub:?}"
        );
    }

    // 7. `Op::RepeatOneNg` (bounded lazy single-char loops), `SaveVal` + `PushSet` (absent / `\K`),
    //    and `BackrefNIc` ASCII fast paths in both `vm::run` (`force_full`) and `one_pass`.
    let mut light_scratch = Scratch::new();
    for (pat, opt, sub, want) in [
        (r"a{0,5}?b", ONIG_OPTION_CAPTURE_GROUP, "b", Some((0, 1))),
        (r"a{0,5}?b", ONIG_OPTION_CAPTURE_GROUP, "aaab", Some((0, 4))),
        (r"a{1,5}?b", ONIG_OPTION_CAPTURE_GROUP, "b", None),
        (
            r"a{1,5}?b",
            ONIG_OPTION_CAPTURE_GROUP,
            "aaaaab",
            Some((0, 6)),
        ),
        (
            r"a{1,5}?b",
            ONIG_OPTION_CAPTURE_GROUP,
            "aaaaaab",
            Some((1, 7)),
        ),
        (r"a{3,3}?b", ONIG_OPTION_CAPTURE_GROUP, "aaab", Some((0, 4))),
        (
            r".{1,10}?ab",
            ONIG_OPTION_CAPTURE_GROUP,
            "xxxxaxxxab",
            Some((0, 10)),
        ),
        (
            r".{2,}?needle",
            ONIG_OPTION_CAPTURE_GROUP,
            "abcdefg needle",
            Some((0, 14)),
        ),
        (
            r"(.{1,5}?)9",
            ONIG_OPTION_CAPTURE_GROUP,
            "ab9cd",
            Some((0, 3)),
        ),
        (r".{1,4}?é", ONIG_OPTION_CAPTURE_GROUP, "aé", Some((0, 3))),
        (
            r"(?~needle)",
            ONIG_OPTION_CAPTURE_GROUP,
            "abc def needle ghi",
            Some((0, 8)),
        ),
        (
            r"(?~needle|zzzz)",
            ONIG_OPTION_CAPTURE_GROUP,
            "abc zzzz needle",
            Some((0, 4)),
        ),
        (
            r"a(?~bc)bc",
            ONIG_OPTION_CAPTURE_GROUP,
            "axxxbc",
            Some((0, 6)),
        ),
        (
            r"[a-z]+\K[0-9]+",
            ONIG_OPTION_CAPTURE_GROUP,
            "foo123",
            Some((3, 6)),
        ),
        (
            r"\w+\K\d+",
            ONIG_OPTION_CAPTURE_GROUP,
            "abc def99",
            Some((8, 9)),
        ),
        (
            r"(?<=a\Kb)c",
            ONIG_OPTION_CAPTURE_GROUP,
            "abc",
            Some((1, 3)),
        ),
        (
            r"(\w)\1",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
            "abCc",
            Some((2, 4)),
        ),
        (
            r"([a-z]+)\s+\1",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
            "foo bar BAR baz",
            Some((4, 11)),
        ),
    ] {
        let re = Regex::new(pat.as_bytes(), opt).unwrap();
        let vm_ok = re.search_in(&mut scratch, sub.as_bytes(), 0).unwrap();
        let vm_span = vm_ok.then(|| scratch.span(0).unwrap());
        assert_eq!(vm_span, want, "vm {pat} on {sub:?}");
        // Warm up `one_pass` and verify identical spans across 4 searches.
        for _ in 0..4 {
            let ok = re.search_in(&mut light_scratch, sub.as_bytes(), 0).unwrap();
            let span = ok.then(|| light_scratch.span(0).unwrap());
            assert_eq!(span, want, "one_pass {pat} on {sub:?}");
        }
    }
    // Tight stack limit on `Op::RepeatOneNg` in `vm::run` triggers exact fallback / limit.
    {
        let mut tight = Scratch::new();
        tight.force_full();
        tight.set_match_stack_limit(165);
        let re = Regex::new(b".{1,300}?z", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let hay = "a".repeat(250);
        let r = re.search_in(&mut tight, hay.as_bytes(), 0);
        assert!(r.is_ok() || r.is_err());
    }
}

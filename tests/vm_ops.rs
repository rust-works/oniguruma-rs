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
    "[a-z]+@",
    "[^,]+,",
    "[^z]+漢字",
    "[a-z]+a",
    "[^z]+?漢字",
    ".*?漢字",
    "(?m).*?漢字",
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
    "abc@def,漢字xyz漢字",
    "éaaaaaaaaaaaaaaaaaaaaaaaaaa漢字",
];

#[test]
fn every_operation_runs() {
    let mut scratch = Scratch::new();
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
                // a limit for the retries of a search leaves all to the matcher that has no bounds
                // checks
                for (start, retries) in [(0, 0), (0, 100_000), (1, 100_000)] {
                    scratch.set_retry_limit_in_search(retries);
                    matched +=
                        usize::from(re.search_in(&mut scratch, s.as_bytes(), start) == Ok(true));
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

/// The matcher goes on after a match, and with what it had of the groups. A limit for the retries
/// of a search, even one that is never met, leaves all to it.
#[test]
fn the_longest_match_with_groups() {
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_search(100_000);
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

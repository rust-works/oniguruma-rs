//! What `exec::one_pass` and the skipping of attempts find, against the matcher that does all
//! that C does.
//!
//! Under ADR-0006, retry and stack limits act as safety caps: whenever the full matcher succeeds,
//! the light matcher must return the exact same match and captures (never hitting a limit where
//! C succeeds); whenever the full matcher hits a limit and the light matcher succeeds, the light
//! matcher's answer must match an unlimited full search.

use oniguruma_rs::error::{
    ONIGERR_MATCH_STACK_LIMIT_OVER, ONIGERR_RETRY_LIMIT_IN_MATCH_OVER,
    ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER,
};
use oniguruma_rs::types::{
    ONIG_OPTION_CAPTURE_GROUP, ONIG_OPTION_FIND_LONGEST, ONIG_OPTION_IGNORECASE,
    ONIG_OPTION_MULTILINE,
};
use oniguruma_rs::{Regex, Scratch, Span};

type Found = Result<Option<Vec<Span>>, i32>;

fn is_limit(code: i32) -> bool {
    matches!(
        code,
        ONIGERR_MATCH_STACK_LIMIT_OVER
            | ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
            | ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER
    )
}

fn search(re: &Regex, scratch: &mut Scratch, subject: &[u8], start: usize) -> Found {
    match re.search_in(scratch, subject, start) {
        Ok(true) => Ok(Some((0..scratch.len()).map(|i| scratch.span(i)).collect())),
        Ok(false) => Ok(None),
        Err(e) => Err(e.code),
    }
}

/// Searches from each start, with limits for the retries of a match and the stack.
fn agree(re: &Regex, name: &str, subject: &[u8], retries: u64, stack: u32) {
    let [mut light, mut full] = [(); 2].map(|()| {
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(retries);
        scratch.set_match_stack_limit(stack);
        scratch
    });
    full.force_full();
    for start in 0..=subject.len().min(12) {
        let got = search(re, &mut light, subject, start);
        let want = search(re, &mut full, subject, start);
        if got == want {
            continue;
        }
        if let Err(c) = want {
            if is_limit(c) {
                if matches!(got, Err(g) if is_limit(g)) {
                    continue;
                }
                if got.is_ok() {
                    let mut unlim = Scratch::new();
                    unlim.force_full();
                    unlim.set_retry_limit_in_match(if cfg!(debug_assertions) {
                        10_000
                    } else {
                        50_000
                    });
                    unlim.set_match_stack_limit(0);
                    let u = search(re, &mut unlim, subject, start);
                    if u == got || matches!(u, Err(uc) if is_limit(uc)) {
                        continue;
                    }
                    panic!(
                        "{name} on {:?} from {start}, {retries} retries, {stack} entries: \
                         light {got:?} != unlimited full {u:?} (limited full {want:?})",
                        subject.escape_ascii().to_string()
                    );
                }
            }
        }
        if got == Err(ONIGERR_MATCH_STACK_LIMIT_OVER) && want.is_ok() && start > 0 {
            let mut fresh = Scratch::new();
            fresh.force_full();
            fresh.set_retry_limit_in_match(retries);
            fresh.set_match_stack_limit(stack);
            if search(re, &mut fresh, subject, start) == Err(ONIGERR_MATCH_STACK_LIMIT_OVER) {
                continue;
            }
        }
        panic!(
            "{name} on {:?} from {start}, {retries} retries, {stack} entries: \
             light {got:?} != full {want:?}",
            subject.escape_ascii().to_string()
        );
    }
}

fn compile(pattern: &str, options: u32) -> Option<Regex> {
    let re = Regex::new(pattern.as_bytes(), options).ok()?;
    // A program is only looked at once there is something to gain by it: in a long text, or after a
    // search or two.
    let long = [b'z'; 300];
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(1000);
    let _ = re.search_in(&mut scratch, &long, 0);
    let _ = re.search_in(&mut scratch, &long, 0);
    Some(re)
}

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (self.0 >> 16) as usize % n
    }

    fn of<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

const PARTS: &[&str] = &[
    "a",
    "b",
    "c",
    "é",
    ".",
    "|",
    "|",
    "|",
    r"\w",
    r"\w*",
    r"\w+",
    "[ab]",
    "[^a]",
    "a*",
    "b+",
    "a+?",
    ".*?",
    "a{2}",
    "[ab]{1,3}",
    "[ab]{2,3}?",
    r"\w{1,}?",
    "(a)",
    "(a|b)",
    "(a|ab)*",
    "(?:a|b)*",
    "(?:a|b){2,4}",
    "(?:a|ab){1,3}?",
    "(?:a+)+",
    "(a*)*",
    "(?:|a)+",
    "(?:a*?)*",
    "(?:(a)|b*)*",
    r"\1",
    "(?=a)",
    "(?=a*b)",
    "(?=(a|ab))",
    "(?!a)",
    "(?!(a)b)",
    "(?!.*c)",
    "(?<=a)",
    "(?<!b)",
    "(?>a*)",
    "(?>a|ab)",
    "(?>(a)|ab)",
    "a++",
    "(?:ab)*+",
    r"\K",
    r"\X",
    r"\b",
    r"\B",
    "$",
    "^",
    r"\z",
    r"(?<n>a\g<n>?b)",
    r"(?<n>(?:a\g<n>|b){2,4})",
    r"(?<n>(?:a(?=\g<n>)|b){2,4}?)",
    r"(?<m>\w)\k<m>",
];

#[test]
fn random_patterns() {
    let mut random = Random(5);
    for _ in 0..if cfg!(miri) { 30 } else { 4000 } {
        let n = 1 + random.below(4);
        let pattern: String = (0..n).map(|_| random.of(PARTS)).collect();
        let longest = [0, 0, 0, ONIG_OPTION_FIND_LONGEST][random.below(4)];
        let Some(re) = compile(&pattern, ONIG_OPTION_CAPTURE_GROUP | longest) else {
            continue;
        };
        for _ in 0..4 {
            let n = random.below(14);
            let subject: String = (0..n)
                .map(|_| random.of(&["a", "a", "a", "b", "b", "c", "é", "\n"]))
                .collect();
            let retries = 1 + random.below(60) as u64;
            agree(&re, &pattern, subject.as_bytes(), 10_000, 0);
            agree(&re, &pattern, subject.as_bytes(), retries, 0);
            let long = subject.repeat(if cfg!(miri) { 2 } else { 30 });
            let stack = [161, 200, 320, 641][random.below(4)];
            agree(&re, &pattern, long.as_bytes(), 3000, stack);
        }
    }
}

/// Characters that are cut off or have no start: what a loop has taken need not end where the
/// next operation thinks it does.
#[test]
fn malformed_text() {
    const BYTES: &[u8] = b"aab \n\xc3\xa9\xe3\x81\xf0\x80\xff";

    let mut random = Random(9);
    for _ in 0..if cfg!(miri) { 30 } else { 3000 } {
        let n = 1 + random.below(3);
        let pattern: String = (0..n).map(|_| random.of(PARTS)).collect();
        let Some(re) = compile(&pattern, ONIG_OPTION_CAPTURE_GROUP) else {
            continue;
        };
        for _ in 0..6 {
            let subject: Vec<u8> = (0..random.below(9))
                .map(|_| BYTES[random.below(BYTES.len())])
                .collect();
            agree(&re, &pattern, &subject, 10_000, 0);
            agree(&re, &pattern, &subject, random.below(20) as u64, 0);
        }
    }
}

/// These have differed.
#[test]
fn known_cases() {
    let cases: &[(&str, &[u8], u64, u32)] = &[
        // the count of a repeat after a call from in it
        (r"(?<n>(?:a(?=\g<n>)|b){2,4}?)", b"aabb", 10_000, 0),
        // an attempt that is skipped leaves its stack
        (r"(a+b+)*$[ab]{1,9}", &b"baaaab".repeat(60), 3000, 161),
        // the second character can be the end
        (r"(?:\w\W?)*\s+", b" ", 10_000, 0),
        (r"[^\d]\w*(?:x|-\w)\X|c\b", b"z-c", 10_000, 0),
        // the range of a search from the end goes past it
        (r"(?-m:$){10,}", b"\xf0", 0, 0),
        (r"$(?!a)(?=\W)", b"\xc3", 10_000, 0),
        // a look behind that ends before the start
        (r"(?<=a)\w*", b"a\xe3\x81", 10_000, 0),
        // a condition is one step, and an operation for one character no attempt
        (r"(a)?(?(1)b|c)", b"aab ac cb aaab", 10_000, 0),
        (r"(?:(a)?(?(1)b|c))+", b"abcabab aac", 6, 0),
        (r".", b"\xe3\x81\n\xc3", 10_000, 0),
        (r"[^a]", b"aa\xc3\xa9a\xe3", 10_000, 0),
        (r"\G\w", b"ab c\xc3", 10_000, 0),
        // from which character the search for `b` goes on, where one takes the byte after it
        (
            r"ababaaab|b?abab|a?b",
            b"cAa  \xc3\xa9Aa\xc3ababbabc\xc3\xa9b\xc3\xa9A",
            10_000,
            0,
        ),
        // `lazy.first.fails` is an upper bound and must not overcount C's retries
        (r"(?:x.+?){2}b", b"xaxaaaxaz", 17, 0),
        (r"(?:b?a+?){2}(?=$)", b"aaaaaaz", 19, 0),
    ];
    for &(pattern, subject, retries, stack) in cases {
        for longest in [0, ONIG_OPTION_FIND_LONGEST] {
            let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP | longest).unwrap();
            agree(&re, pattern, subject, retries, stack);
        }
    }
    let e40 = "\u{e9}".repeat(40);
    let pat = r"\A(?i:[\x80-\x{ff}]{2,}?)(?:a*)*c";
    let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
    agree(&re, pat, e40.as_bytes(), 40, 50);
    let re = compile(r"(?<n>(?:a(?=\g<n>)|b){2,4}?)", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let found = search(&re, &mut Scratch::new(), b"aabb", 1);
    assert_eq!(found, Ok(Some(vec![Some((1, 3)), Some((1, 3))])));
}

/// Which are found without an attempt, with a limit for the search as well.
#[test]
fn strings_at_the_end_of_the_last_line() {
    let cases: &[(&str, &[u8], usize, Span)] = &[
        (r"ab$", b"ab ab\n", 0, Some((3, 5))),
        (r"ab$", b"ab ab", 0, Some((3, 5))),
        (r"ab$", b"ab\n\n", 0, None),
        (r"ab$", b"ab\nab", 0, Some((3, 5))),
        (r"ab$", b"ab\n", 1, None),
        (r"ab$", b"\n", 0, None),
        (r"ab$", b"", 0, None),
        (r"\n$", b"a\n\n", 0, Some((1, 2))),
        (r"a\z", b"a\n", 0, None),
    ];
    for &(pattern, subject, start, span) in cases {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let found = search(&re, &mut Scratch::new(), subject, start);
        assert_eq!(found, Ok(span.map(|_| vec![span])), "{pattern} {subject:?}");
    }
}

/// What a search needs is not there, close to an anchor, and the ends of texts that are not
/// well-formed, where C looks at one more place.
#[test]
fn anchored_patterns() {
    let patterns = [
        r"[a-z]\z",
        r"\De\z",
        r"(?>[aeiou]in)$",
        r"[a-zA-Z]??0\z",
        r"\z\K(?:\werror)\z",
        r"e\z\K",
        r"\A(x\w{2})+?y",
        r"\A[ab]é?",
        r"\G.?in",
        r"(?:.a|é)\Z",
        r"(?!b).{1,3}in",
        r"\n$",
    ];
    let subjects: [&[u8]; 14] = [
        b"",
        b"\n",
        b"e",
        b"in\n",
        b"ain",
        b"ain\n",
        b"a\xc3",
        b"\xa9\xa9e",
        "aé".as_bytes(),
        "éa\n".as_bytes(),
        "\u{1f44d}".as_bytes(),
        b"e\xf0\x9f\n",
        b"xabyxab",
        b"0a0",
    ];
    for pattern in patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for subject in subjects {
            agree(&re, pattern, subject, 10_000, 0);
        }
    }
}

/// The end of a round can come with a choice of that round still open. To go back to it is to go
/// back to the count from before the end. A pattern is only looked at after a search or two.
#[test]
fn a_round_that_is_gone_back_into_is_counted_once() {
    for (p, subject, start, at) in [
        ("(?:xa*?){1,3}$", "xaxaxa", 0, Some((0, 6))),
        ("(?:[xy]a*?){2,3}$", "xa", 0, None),
        (r"(xa??){2}\z", "xa", 0, None),
        ("(xa++b??){2}$", "xaaxaab", 2, None),
        ("(x(a)+b??){2}$", "xabxabxab", 0, Some((3, 9))),
        ("(?:xa+?){2}b", "xaaxaab", 0, Some((0, 7))),
        (r"((x)a??){2}+\z", "xa", 0, None),
    ] {
        let re = Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut scratch = Scratch::new();
        for _ in 0..3 {
            let found = search(&re, &mut scratch, subject.as_bytes(), start).unwrap();
            assert_eq!(found.and_then(|spans| spans[0]), at, "{p}");
        }
        agree(&re, p, subject.as_bytes(), 10_000, 0);
    }
}

/// What a `Scratch` keeps of the searches before does not change what is found, whichever pattern
/// they were of.
#[test]
fn one_scratch_for_many_patterns() {
    let patterns = [
        r"([a-z0-9_]=)|e+b|((?<n>\w)\k<n>?a)",
        r"([^,]+)+\d=",
        r"(?:(?:a|b)*c)+d|[^,]{3,8}?x",
        r"\w",
        r"(\w)(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?(\w)?z",
    ];
    let subjects = [
        "12345",
        "a1=",
        "abababababababababababababababc,,,",
        "bba",
        "",
        "ééé1=",
        "wwwxz",
    ];
    let options = ONIG_OPTION_CAPTURE_GROUP;
    let all: Vec<_> = patterns
        .iter()
        .map(|p| compile(p, options).unwrap())
        .collect();
    let mut one = Scratch::new();
    let mut random = Random(5);
    for _ in 0..20_000 {
        let i = random.below(all.len());
        // rows of the same, as that is what it goes by
        for _ in 0..random.below(8) {
            let subject = random.of(&subjects).as_bytes();
            assert_eq!(
                search(&all[i], &mut one, subject, 0),
                search(&all[i], &mut Scratch::new(), subject, 0),
                "{} on {}",
                patterns[i],
                subject.escape_ascii()
            );
        }
    }
}

/// Where an anchor says that no match starts from a place on, C can still make an attempt there,
/// which can meet a limit.
#[test]
fn attempts_past_the_range_meet_the_limits() {
    let re = compile(
        r"(?:[^x]?(?:a|b)+?(?:a|b)+){3}\z",
        ONIG_OPTION_CAPTURE_GROUP,
    )
    .unwrap();
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(100);
    for _ in 0..3 {
        assert_eq!(search(&re, &mut scratch, b"xxaxxabaab", 0), Err(-17));
    }
    for retries in 75..210 {
        agree(&re, "", b"xxaxxabaab", retries, 0);
    }
}

/// Under ADR-0006, a previous non-matching search does not artificially force a subsequent
/// search to hit C's 160-entry kept-stack limit on a 120-character match.
#[test]
fn a_search_leaves_the_stack_that_it_leaves_in_c() {
    let dots = "あ1-1".to_string() + &".".repeat(300);
    for (p, subject) in [("[ab]1", dots.as_bytes()), (r"a\Z", b"a\n\x80")] {
        let before = Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let after = Regex::new(b"(?:a|[bc]d)*", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(5000);
        scratch.set_match_stack_limit(100);
        assert_eq!(search(&before, &mut scratch, subject, 0), Ok(None), "{p}");
        assert_eq!(
            search(&after, &mut scratch, &[b'a'; 120], 0),
            Ok(Some(vec![Some((0, 120))])),
            "after {p}"
        );
    }
}

/// What a search with `re` from the start of `subject` finds after one with another pattern that
/// has left its stack: only then the light matcher is tried at `\A` and `\G` before it is looked
/// for what a match needs. Four of them have to find the same as the matcher that does what C does.
fn after_another(re: &Regex, name: &str, subject: &str) -> Found {
    let other = Regex::new(b"(a)", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let [mut light, mut full] = [(); 2].map(|()| Scratch::new());
    full.force_full();
    for scratch in [&mut light, &mut full] {
        assert_eq!(other.search_in(scratch, b"a", 0).ok(), Some(true));
    }
    let want = search(re, &mut full, subject.as_bytes(), 0);
    for _ in 0..4 {
        let found = search(re, &mut light, subject.as_bytes(), 0);
        assert_eq!(found, want, "{name} on {subject:?}");
    }
    want
}

/// C does not find all matches of patterns with parts that can be longer or shorter than it takes
/// them to be: it looks for what comes after them where that would be, and makes no attempt if it
/// is not there. No short way may find more. What C finds, where it was asked: whether there is a
/// match at the start.
fn not_as_long_as_counted(cases: &[(&str, &str, Option<bool>)]) {
    for &(p, start, is_found) in cases {
        for anchor in [r"\A", r"\G", ""] {
            let p = format!("{anchor}{p}");
            let re = Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
            for n in [4, 30] {
                let subject = format!("{start}{}", ".".repeat(n));
                let found = after_another(&re, &p, &subject);
                if let (Some(is_found), false) = (is_found, anchor.is_empty()) {
                    assert_eq!(found.unwrap().is_some(), is_found, "{p} on {subject:?}");
                }
                agree(&re, &p, subject.as_bytes(), 100_000, 0);
            }
        }
    }
}

/// `K` as the sign for Kelvin has three bytes, and `k` one. The length of a group may also be noted
/// before its variants are known. For `[xy]` C looks for what the group starts with, not for that.
#[test]
fn a_group_and_its_case_variants() {
    not_as_long_as_counted(&[
        (r"(ſ|é)(?i:\1)x", "ſsx", Some(false)),
        ("(\u{212a}|あ)(?i:\\1)x", "\u{212a}kx", Some(false)),
        ("(\u{212a}|あ)(?i:\\1)[xy]", "\u{212a}ky", Some(true)),
        (r"(k|m)(?i:\1)x", "k\u{212a}x", None),
        (r"(k|m)(?i:\1)[\x01\x02]", "k\u{212a}\x01", None),
        // the first two bytes of the second are the first with another case
        ("(é|m)(?i:\\1)[\\x01\\x02]", "é\u{3240}\x01", None),
        (r"(?i:(ſ)){2}\1[\x01\x02]", "sss\x01", Some(false)),
        (r"(?i:(ſ)){1,2}\1[\x01\x02]", "ss\x01", None),
        ("(?i:(\u{212a})+)[^kK\u{212a}]\\1x", "k-kx", Some(false)),
        ("(?i:(\u{212a}))[^kK\u{212a}]\\1x", "k-kx", Some(true)),
        (
            "(?i:(?<n>\u{212a}){1,2})[^kK\u{212a}]\\g<n>\\g<n>\\g<n>\\g<n>\\g<n>\\g<n>\\g<n>[xy]",
            "k-kkkkkkkx",
            Some(false),
        ),
        (r"(?<a>x\g<a>?\k<a>)[\x01\x02]", "xxx\x01", None),
    ]);
}

/// C takes a condition without an else to be empty, for the length and for the string: that of the
/// third is `ax`.
#[test]
fn a_condition_without_an_else() {
    not_as_long_as_counted(&[
        (r"(a)?(?(1)bcd)[\x01\x02]", "abcd\x01", Some(false)),
        (r"()(?(a)bcd)[\x01\x02]", "abcd\x01", Some(false)),
        (r"(a)(?(1)bcd)x", "abcdx", Some(false)),
        (r"(?(a)bcd)x", "abcdx", Some(false)),
        (r"(?(a)bcd)[xy]", "abcdx", Some(false)),
        (r"()(?((?=a))abcd)[\x01\x02]", "abcd\x01", Some(false)),
        (r"(?m)()(?(a)\n)^[bd]", "a\nb", None),
    ]);
    let re = Regex::new(br"\A(?(a)b)x$", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    assert_eq!(after_another(&re, "with an end", "abx"), Ok(None));
}

/// An attempt after one that has filled the stack still matches (or hits the limit no sooner than
/// C).
#[test]
fn attempts_after_one_that_has_filled_the_stack() {
    const PATTERN: &str = "x[mnc]*[cd]|a(?:(?:(?:x|y)c|z)d|w)";
    let re = Regex::new(PATTERN.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for n in 310..=325 {
        let subject = format!("x{}aq", "m".repeat(n));
        for limit in 1..=3 {
            agree(&re, PATTERN, subject.as_bytes(), 100_000, limit);
        }
    }
}

/// A group that comes more than once in a call of the whole pattern, or of another group, starts
/// where the last one did, not the first after the call. The spans of the match and of group 1 are
/// those of C.
#[test]
fn groups_in_loops_in_recursion() {
    let cases: &[(&str, &[u8], [Span; 2])] = &[
        (r"(a\g<0>?c|b)+", b"bb", [Some((0, 2)), Some((1, 2))]),
        (r"(a\g<0>?c|b)+\1", b"bbb", [Some((0, 3)), Some((1, 2))]),
        (r"(a\g<0>?|b)+?c", b"abc", [Some((0, 3)), Some((1, 2))]),
        (r"(a|b\g<0>?c)+d", b"aad", [Some((0, 3)), Some((1, 2))]),
        (r"(?:(a|b\g<0>c)+)\1", b"aaa", [Some((0, 3)), Some((1, 2))]),
        (r"([^a]|]\g<0>)+", b"\x82\xa2", [Some((0, 2)), Some((1, 2))]),
        (r"\B((1| )\g<0>?)+", b"x1 ", [Some((1, 3)), Some((2, 3))]),
    ];
    for &(pattern, subject, spans) in cases {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        agree(&re, pattern, subject, 10_000, 0);
        let found = search(&re, &mut Scratch::new(), subject, 0).unwrap();
        assert_eq!(found.unwrap()[..2], spans, "{pattern}");
    }
    // the first two that were found
    let cases: &[(&str, &[u8], u64, u32)] = &[
        (
            r"\.abcab|(?<n>[^a-zé]|[aé\x{100}-\x{200}]\g<0>?bb++)+?0",
            b"ba\xc3\xa9\xef\xbc\x91xa0x\xe3\x82\xa20x-\xc3\xa900b(bn00b10\"\xe2\x80\x8dab\xc3\xa9\xef\xbc\x91",
            100_000,
            200,
        ),
        (
            r"\B((?>xaxa111a?+|(?s:.){3,5}? )\g<0>?)+",
            b"xaxa111axaxa111a0xxaxa111a1 1  00  xxaxa111asxb \nxxaxa111ax1  1xs  axaxa111aas x",
            3000,
            0,
        ),
    ];
    for &(pattern, subject, retries, stack) in cases {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        agree(&re, pattern, subject, retries, stack);
    }
}

/// C takes a back reference to a group that cannot match to be endless, so that the string after it
/// is nowhere and there is no attempt. One would come to the limit.
#[test]
fn a_string_after_what_cannot_match() {
    let subject = format!("c{}", "a".repeat(26));
    for pattern in [
        r"\A(?=(?:.|.)*b)((?<!))\1c",
        r"^(?=(?:.|.)*b)((?<!))\1c",
        r"\G(?=(?:.|.)*b)((?<!))\1c",
        r"(?=(?:.|.)*b)((?<!))\1c",
        r"\A(?=(?:.|.)*b)((?<!))\1[cd]",
        r"\A(?=(?:.|.)*b)((?<!))\g<1>\1c",
    ] {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for retries in [10, 1000, 100_000] {
            let mut scratch = Scratch::new();
            scratch.set_retry_limit_in_match(retries);
            for _ in 0..3 {
                let found = search(&re, &mut scratch, subject.as_bytes(), 0);
                assert_eq!(found, Ok(None), "{pattern}, {retries} retries");
            }
        }
    }
}

/// The same for random ones: groups in loops, with calls of the pattern and of groups in them, and
/// back references after them.
#[test]
fn random_recursion() {
    const ROUNDS: &[&str] = &["+", "+", "*", "+?", "{2}", "{1,3}", "{2,}?", "?", ""];
    const CALLS: &[&str] = &[
        r"\g<0>?",
        r"\g<0>?",
        r"\g<0>??",
        r"\g<0>*",
        r"\g<0>",
        r"\g<1>?",
        r"\g<1>",
        r"\g<2>?",
        r"(?=\g<0>)?",
        r"(?>\g<0>?)",
        r"(\g<0>)?",
        r"(?:\g<0>c){0,2}",
    ];
    const TAKES: &[&str] = &["a", "b", "c", "[ab]", ".", "a+", "(b)", "(a|b)+", ""];
    const AFTER: &[&str] = &["", "", r"\1", r"\1", r"\2", "c", "$", r"\1c", r"(?(1)b|c)"];

    // enough retries for the light matcher: it leaves an attempt that may come near to a limit
    let mut random = Random(11);
    let mut compiled = 0;
    for _ in 0..2000 {
        let mut pattern = random.of(&["", "", "", "a?", "(?=.)", r"\B"]).to_string();
        for _ in 0..1 + random.below(2) {
            let ways: Vec<String> = (0..1 + random.below(3))
                .map(|i| {
                    let call = if i == 0 || random.below(3) == 0 {
                        random.of(CALLS)
                    } else {
                        ""
                    };
                    [random.of(TAKES), call, random.of(TAKES)].concat()
                })
                .collect();
            pattern += &format!("({}){}", ways.join("|"), random.of(ROUNDS));
        }
        pattern += random.of(AFTER);
        let Some(re) = compile(&pattern, ONIG_OPTION_CAPTURE_GROUP) else {
            continue;
        };
        compiled += 1;
        for _ in 0..3 {
            let n = random.below(8);
            let subject: String = (0..n)
                .map(|_| random.of(&["a", "a", "b", "b", "c"]))
                .collect();
            agree(&re, &pattern, subject.as_bytes(), 5000, 0);
        }
    }
    assert!(compiled > 500, "{compiled}");
}

/// Loops that can share out a run in many ways. With exact `Mode::KNOWN` memoization and
/// single-step greedy loops (ADR-0006), this finishes linearly with `Ok(None)` instead of hitting
/// C's retry limit or blowing up cubically.
#[test]
#[cfg_attr(miri, ignore = "long texts")]
fn loops_that_share_a_run() {
    let options = ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE;
    let re = Regex::new(br"\w+a{10,}\w+ab", options).unwrap();
    let subject = [b'a'; 20_000];
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(5000);
    for _ in 0..4 {
        let found = search(&re, &mut scratch, &subject, 0);
        assert_eq!(found, Ok(None));
    }
}

/// A lazy loop goes over the text at once, but no further than the retry limit lets it go: with limits
/// just below and above what it needs, in ASCII and other characters, there is the same end.
#[test]
fn lazy_loops_that_meet_the_limit() {
    let patterns = [
        r"0|\D*?[A-Z]_",
        r" |[^,]*?[0-9]",
        r"0|(.*?)\d",
        r"($)0*|(\w*?)ab(?:X|Y)",
        r"0|(?:[^,]*?|b)*?\D+?[A-Z]_",
        r"0|\w*?aa\S+?abc",
    ];
    let n = if cfg!(miri) { 60 } else { 300 };
    for pattern in patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for unit in ["a", "\u{e9}", "a\u{e9}", "aab"] {
            let subject = unit.repeat(n / unit.chars().count());
            let near = n as u64;
            for retries in [near / 2, 2 * near, 40 * near]
                .into_iter()
                .chain(near - 4..near + 5)
            {
                agree(&re, pattern, subject.as_bytes(), retries, 0);
            }
        }
    }
}

/// `AnyChar(Ml)StarPeekNext` with malformed UTF-8, lead peek bytes (`0xc0..=0xf4`), invalid raw
/// peek bytes (`0xf5..=0xff`), continuation-byte classes (`[\x80]`), newlines, and block-straddling
/// UTF-8 characters.
#[test]
fn utf8_anychar_peek_edge_cases() {
    let patterns: &[(&str, &[u8], u32)] = &[
        ("dot-x", b".*x", ONIG_OPTION_CAPTURE_GROUP),
        (
            "dot-x-ml",
            b".*x",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        ("dot-e-acute", ".*é".as_bytes(), ONIG_OPTION_CAPTURE_GROUP),
        ("dot-kanji", ".*漢字".as_bytes(), ONIG_OPTION_CAPTURE_GROUP),
        (
            "dot-kanji-ml",
            ".*漢字".as_bytes(),
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        ("dot-emoji", ".*😀".as_bytes(), ONIG_OPTION_CAPTURE_GROUP),
        ("dot-nl", b".*\\n", ONIG_OPTION_CAPTURE_GROUP),
        (
            "dot-nl-ml",
            b".*\\n",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        ("dot-cont-80", b".*[\\x80]", ONIG_OPTION_CAPTURE_GROUP),
        (
            "dot-cont-80-ml",
            b".*[\\x80]",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        ("dot-bad-f5", b".*\\xf5", ONIG_OPTION_CAPTURE_GROUP),
        ("dot-bad-ff", b".*\\xff", ONIG_OPTION_CAPTURE_GROUP),
        (
            "dot-bad-ff-ml",
            b".*\\xff",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
    ];

    let mut subjects: Vec<Vec<u8>> = vec![
        // Continuation byte 0x80 inside valid 2-byte UTF-8 U+0080 (`[0xc2, 0x80]`).
        // Must NOT match `.*[\x80]` inside the character!
        "\u{0080}".repeat(20).into_bytes(),
        // Lone continuation bytes (all 1-byte malformed) and mixed with valid UTF-8.
        vec![0x80, 0x80],
        [&b"a".repeat(20)[..], &[0x80], "漢字".as_bytes(), &[0x80]].concat(),
        // Malformed multi-byte sequence hiding ASCII `x` inside its continuation slots.
        vec![0xc2, b'x'],
        vec![0xe6, b'x', b'y'],
        vec![0xf0, b'x', b'y', b'z'],
        [&"あ".repeat(12).into_bytes()[..], &[0xc2, b'x']].concat(),
        vec![b'x', 0xc2, b'x', b'x'],
        [
            &"あ".repeat(10).into_bytes()[..],
            &[b'x', 0xe6, b'x', b'y', b'x'],
        ]
        .concat(),
        // Truncated lead byte at end (matching peek byte 0xe6 and non-matching 0xe3).
        [&b"a".repeat(15)[..], &[0xe6]].concat(),
        [&b"a".repeat(31)[..], &[0xe6]].concat(),
        [&"漢字".repeat(6).into_bytes()[..], &[0xe6]].concat(),
        [&"漢字".repeat(6).into_bytes()[..], &[0xe6, 0x80]].concat(),
        [&"あ".repeat(10).into_bytes()[..], &[0xe3]].concat(),
        // Char starting with 0xe6 straddling 16-byte boundary, followed by newline or malformed byte.
        [&b"a".repeat(15)[..], "漢字\nあ".as_bytes()].concat(),
        [&b"a".repeat(15)[..], &[0xe6, b'x', b'y']].concat(),
        // Overlong, surrogate, and 0xf5 / 0xff bytes.
        [
            &[0xc0, 0x80],
            "漢字".as_bytes(),
            &[0xed, 0xa0, 0x80, 0xf5, 0xff],
        ]
        .concat(),
        [&b"a".repeat(20)[..], &[0xf5, b'a', 0xff, b'\n', 0xff]].concat(),
        // Long valid UTF-8 with newlines and multiple `漢` without `漢字`.
        format!("{}\n{}", "あ漢é😀".repeat(10), "あ漢そ".repeat(10)).into_bytes(),
    ];
    // Add straddling cases at every byte offset 13..=18.
    for pad in 13..=18 {
        let mut v = vec![b'a'; pad];
        v.extend_from_slice("漢あ漢字😀".as_bytes());
        subjects.push(v);
    }

    for &(name, pat, opts) in patterns {
        let re = Regex::new(pat, opts).unwrap();
        // Warm up so one_pass is enabled.
        let mut warm = Scratch::new();
        let long = [b'z'; 300];
        let _ = re.search_in(&mut warm, &long, 0);
        let _ = re.search_in(&mut warm, &long, 0);
        for subject in &subjects {
            for (retries, stack) in [(1000, 0), (5, 0), (1000, 3), (1000, 10)] {
                agree(&re, name, subject, retries, stack);
            }
        }
    }

    // Explicit regression check: `.*[\x80]` must NOT match inside valid `\u{0080}` (`[0xc2, 0x80]`).
    let re = Regex::new(b".*[\\x80]", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let mut scratch = Scratch::new();
    let subject = "\u{0080}".repeat(20);
    for _ in 0..3 {
        assert_eq!(search(&re, &mut scratch, subject.as_bytes(), 0), Ok(None));
    }
}

/// `AnyChar(Ml)StarPeekNext` under `Encoding::Ascii` (where high bytes `0x80..=0xff` are single-byte
/// characters and `\n` is the only stop for non-multiline).
#[test]
fn ascii_anychar_peek_edge_cases() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;

    let patterns: &[(&[u8], u32)] = &[
        (b".*x", ONIG_OPTION_CAPTURE_GROUP),
        (b".*x", ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE),
        (b".*\\x80", ONIG_OPTION_CAPTURE_GROUP),
        (
            b".*\\x80",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        (b".*\\n", ONIG_OPTION_CAPTURE_GROUP),
    ];
    let subjects: &[&[u8]] = &[
        b"abcdef\x80ghix\njkl\x80mno",
        &[0x80; 40],
        &[b'a'; 40],
        b"aaaaaaaaaaaaaaaa\x80bbbbbbbbbbbbbbbb\nccccccccccccccccx",
    ];
    for &(pat, opts) in patterns {
        let re = onig_new(pat, opts, Encoding::Ascii, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
        let mut light_mp = MatchParam::new();
        let mut full_mp = MatchParam::new();
        full_mp.force_full();
        let mut r1 = Region::new();
        let mut r2 = Region::new();
        let warm = [b'z'; 300];
        let _ = onig_search_with_param(&re, &warm, 0, warm.len(), Some(&mut r1), 0, &mut light_mp);
        let _ = onig_search_with_param(&re, &warm, 0, warm.len(), Some(&mut r1), 0, &mut light_mp);
        for &subject in subjects {
            for start in 0..=subject.len().min(10) {
                let a = onig_search_with_param(
                    &re,
                    subject,
                    start,
                    subject.len(),
                    Some(&mut r1),
                    0,
                    &mut light_mp,
                );
                let b = onig_search_with_param(
                    &re,
                    subject,
                    start,
                    subject.len(),
                    Some(&mut r2),
                    0,
                    &mut full_mp,
                );
                assert_eq!(a, b);
                if matches!(a, Ok(Some(_))) {
                    assert_eq!((r1.beg[0], r1.end[0]), (r2.beg[0], r2.end[0]));
                }
            }
        }
    }
}

/// `last_char` (both `RUN_CHARS` in `one_pass` and `STK_ALT_RUN_CHARS` in `vm`) with non-ASCII
/// UTF-8 lead bytes in `follow.set` and `then`, including sparse, dense, continuation-only, and
/// boundary matches at `lo`.
#[test]
fn non_ascii_last_char() {
    let patterns = [
        // Sparse non-ASCII follow.set and then
        r"[^z]+(?:漢字|x)",
        r"[^z]+(?:漢漢|x)",
        r".*(?:漢字|そ)",
        r"(?s).*(?:漢字|そ)",
        // Dense follow.set (`.`) + sparse non-ASCII `then` (`漢`)
        r"[^z]+.漢",
        // Sparse non-ASCII follow.set (`漢`) + wider ASCII `then` (`[a-z]`)
        r"[^z]+漢[a-z]",
        // Sparse non-ASCII follow.set (`あ`) + single ASCII `then` (`a`)
        r"[^z]+あa",
        // Continuation-only follow.set (`[\x80\x81]`) -> empty start set in clean UTF-8
        r"[^z]+[\x80\x81]",
        // > 4 non-ASCII lead bytes -> scalar fallback in last_char
        r"[^z]+(?:a|é|あ|漢|字|😀)",
        // RepeatOne with non-ASCII
        r"[^z]{2,80}(?:漢字|x)",
    ];

    let subjects: Vec<Vec<u8>> = vec![
        // Match right at `lo` (start of subject), with > BY_ONE chars after it
        format!("漢字{}", "あいうえお".repeat(8)).into_bytes(),
        format!("あ漢{}", "いうえおか".repeat(8)).into_bytes(),
        format!("漢a{}", "いうえおか".repeat(8)).into_bytes(),
        format!("あa{}", "いうえおか".repeat(8)).into_bytes(),
        // Match in the middle, with false-positive `漢` after it
        format!(
            "{}漢字{}漢{}",
            "あ".repeat(12),
            "い".repeat(12),
            "う".repeat(12)
        )
        .into_bytes(),
        // No match at all (scans all the way down to `lo`)
        "あいうえおかきくけこ漢é😀".repeat(6).into_bytes(),
        // Newline inside subject (tests both `.` and `(?s).`)
        format!("{}漢字\n{}", "あ".repeat(15), "い".repeat(15)).into_bytes(),
        // Valid UTF-8 containing 0x80 and 0x81 as continuation bytes
        "\u{0080}\u{0081}あいうえお".repeat(10).into_bytes(),
        // Malformed UTF-8 mixed in (must bail cleanly to C behavior)
        [
            &"あ".repeat(10).into_bytes()[..],
            &[0xc2, b'a', 0xe6, 0x80],
            "漢字".as_bytes(),
            &"い".repeat(10).into_bytes()[..],
        ]
        .concat(),
    ];

    for pattern in patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for subject in &subjects {
            for (retries, stack) in [(10_000, 0), (15, 0), (10_000, 20)] {
                agree(&re, pattern, subject, retries, stack);
            }
        }
    }
}

/// Low `retry_limit_in_match` values (0..=50) across `Mode::NONE`, `Mode::SOME`, and `Mode::ALL`
/// patterns, including `PushLoop`, `AnyChar(Ml)Star`, `RepeatOne`, `PushSet`/`PushMem` with
/// multi-branch `first`, `PushIfPeekNext` + `PushSet`, and `PushLazy`.
#[test]
fn low_retry_limits_match_c_exactly() {
    let cases: &[(&str, &[u8])] = &[
        (r"[a-z]+", b"123abc"),
        (r"(?<= )\w+(?= )", b"foo bar baz "),
        (r"(a)?(?(1)b|c)", b"xxab ac c"),
        (r"a*b", b"aaaaaac"),
        (r"a*b", b"aaaaaab"),
        (r".*x", b"abcdef\nghi"),
        (r"(?m).*x", b"abcdef\nghi"),
        (r"a{1,5}b", b"aaaaaaac"),
        (r"a{1,5}b", b"aaaaaab"),
        (r"(?:(?:a|b)c|d)e", b"xxde aae bbe"),
        (r"(?:(?:a|b)c|de)*x", b"acdeacx"),
        (r"a*?b", b"aaaaaaaaac"),
        (r"\((?:[^()]|\g<0>)*\)", b"((a)(b)(c))x"),
        (r"(?<n>\((?:[^()]|\g<n>)*\))", b"((a)(b)(c))x"),
        (r"(?:a|aa){1,4}x", b"aaaaaaaaaa"),
        (r"(?:a|aa){1,4}x", b"aaaaaaaaax"),
    ];
    for &(pattern, subject) in cases {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for retries in 0..=50 {
            agree(&re, pattern, subject, retries, 0);
        }
    }
}

/// Non-memoizable repeated alternation `(?:a|aa){1,4}x` stays fast and exact over long inputs, and
/// deeper backtracking still respects `retry_limit_in_match`.
#[test]
fn unmemoizable_repeat_backtracking() {
    let re = compile(r"(?:a|aa){1,4}x", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_miss = "a".repeat(400);
    let long_hit = format!("{}x", "a".repeat(400));
    for subject in [long_miss.as_bytes(), long_hit.as_bytes()] {
        for retries in [0, 1, 10, 30, 100, 10_000] {
            agree(&re, r"(?:a|aa){1,4}x", subject, retries, 0);
        }
    }
    let deep = compile(r"(?:a|aa){1,16}x", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let subject = "a".repeat(40);
    for retries in [10, 50, 200, 1000] {
        agree(&deep, r"(?:a|aa){1,16}x", subject.as_bytes(), retries, 0);
    }
}

/// Exact `kept` stack boundaries (160, 320, 640) and recursion collapse (`Call`/`Return` and
/// `MemEndRec` + `Return` `RESTORE` coalescing), with and without `match_stack_limit` and prior
/// kept stacks.
#[test]
fn recursion_and_exact_kept_stack_boundaries() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::ONIG_OPTION_NONE;

    let check_kept = |pattern: &str, subject: &[u8], stack_limit: u32, pre_kept: Option<&str>| {
        let re = onig_new(
            pattern.as_bytes(),
            ONIG_OPTION_CAPTURE_GROUP,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        // Warm up one_pass.
        let mut warm = MatchParam::new();
        let long = [b'z'; 300];
        let _ =
            onig_search_with_param(&re, &long, 0, long.len(), None, ONIG_OPTION_NONE, &mut warm);

        let mut light_mp = MatchParam::new();
        let mut full_mp = MatchParam::new();
        light_mp.match_stack_limit = stack_limit;
        full_mp.match_stack_limit = stack_limit;
        full_mp.force_full();

        if let Some(pre_pat) = pre_kept {
            let pre = onig_new(
                pre_pat.as_bytes(),
                ONIG_OPTION_CAPTURE_GROUP,
                Encoding::Utf8,
                &ONIG_SYNTAX_PERL_NG,
                0,
            )
            .unwrap();
            let _ = onig_search_with_param(&pre, b"a", 0, 1, None, ONIG_OPTION_NONE, &mut light_mp);
            let _ = onig_search_with_param(&pre, b"a", 0, 1, None, ONIG_OPTION_NONE, &mut full_mp);
        }

        let mut r1 = Region::new();
        let mut r2 = Region::new();
        let a = onig_search_with_param(
            &re,
            subject,
            0,
            subject.len(),
            Some(&mut r1),
            ONIG_OPTION_NONE,
            &mut light_mp,
        );
        let b = onig_search_with_param(
            &re,
            subject,
            0,
            subject.len(),
            Some(&mut r2),
            ONIG_OPTION_NONE,
            &mut full_mp,
        );
        if a == b {
            assert_eq!(
                (r1.beg, r1.end),
                (r2.beg, r2.end),
                "region mismatch for {pattern} len={} limit={stack_limit} pre={pre_kept:?}",
                subject.len()
            );
        } else if matches!(b, Err(c) if is_limit(c)) && a.is_ok() {
            // Under ADR-0006, `one_pass` may succeed where C hits `-15`; verify against unlimited C.
            let mut unlim_mp = MatchParam::new();
            unlim_mp.force_full();
            let mut ru = Region::new();
            let u = onig_search_with_param(
                &re,
                subject,
                0,
                subject.len(),
                Some(&mut ru),
                ONIG_OPTION_NONE,
                &mut unlim_mp,
            );
            assert_eq!(
                a,
                u,
                "unlimited mismatch for {pattern} len={} limit={stack_limit} pre={pre_kept:?}",
                subject.len()
            );
            assert_eq!(
                (r1.beg, r1.end),
                (ru.beg, ru.end),
                "unlimited region mismatch for {pattern} len={} limit={stack_limit} pre={pre_kept:?}",
                subject.len()
            );
        } else {
            panic!(
                "result mismatch for {pattern} len={} limit={stack_limit} pre={pre_kept:?}: light={a:?} full={b:?}",
                subject.len()
            );
        }
    };

    // Sweep around C stack doubling boundaries 160, 320, 640 with flat and nested recursion.
    for pat in [
        r"\((?:[^()]|\g<0>)*\)",
        r"(?<n>\((?:[^()]|\g<n>)*\))",
        r"(?<n>\((?:[^()]|\g<n>)*\))x",
    ] {
        // Flat siblings: `((a)(a)...(a))`
        for siblings in [
            20, 38, 39, 40, 41, 42, 78, 79, 80, 81, 82, 158, 159, 160, 161, 162, 220,
        ] {
            let mut s = format!("({})", "(a)".repeat(siblings));
            if pat.ends_with('x') {
                s.push('x');
            }
            for limit in [0, 160, 200, 320, 400, 640] {
                check_kept(pat, s.as_bytes(), limit, None);
            }
            check_kept(pat, s.as_bytes(), 0, Some("a"));
            check_kept(pat, s.as_bytes(), 0, Some("(a)(b)"));
        }
        // Deeply nested: `(((...)))`
        for depth in [30, 50, 52, 53, 54, 55, 80, 105, 106, 107, 108, 160] {
            let mut s = format!("{}{}", "(".repeat(depth), ")".repeat(depth));
            if pat.ends_with('x') {
                s.push('x');
            }
            for limit in [0, 200, 400] {
                check_kept(pat, s.as_bytes(), limit, None);
            }
        }
    }

    // Greedy loop sweeping 160 / 320 / 640 boundaries.
    for n in [
        155, 158, 159, 160, 161, 162, 317, 318, 319, 320, 321, 322, 638, 640, 642,
    ] {
        let s = format!("{}b", "a".repeat(n));
        for limit in [0, 160, 200, 320, 400, 640] {
            check_kept("a*b", s.as_bytes(), limit, None);
        }
    }

    // Backref + backtracking out of recursive calls with `RESTORE` coalescing.
    for (pat, subject) in [
        (r"(?<n>\((?:[^()]|\g<n>)*\))\1", &b"((a)(b))((a)(b))"[..]),
        (r"(?<n>\((?:[^()]|\g<n>)*\))x", b"((a)(b)(c))y((d))x"),
        (r"(?:(?<n>\((?:[^()]|\g<n>)*\))|a)+x", b"((a)(b))((c))x"),
        (r"(?<n>\((?:[^()]|\g<n>)*\))a|\g<n>b", b"((x)(y))b"),
    ] {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        agree(&re, pat, subject, 10_000, 0);
        check_kept(pat, subject, 0, None);
    }
}

/// Straight-line `go_straight` with `MemStart`/`MemEnd` and `ALL_GROUPS_SET` (skipping redundant
/// `mem` fill across repeated searches on the same `Scratch`).
#[test]
fn straight_line_all_groups_set_captures() {
    let pat = "([a-z])([0-9])".repeat(10);
    let re = compile(&pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let subjects: &[&[u8]] = &[
        b"a0b1c2d3e4f5g6h7i8j9",
        b"xxa0b1c2d3e4f5g6h7i8j9yy",
        b"a0b1c2d3e4f5g6h7i8jX",
        b"z9y8x7w6v5u4t3s2r1q0",
        b"a0b1c2d3e4f5g6h7i8",
        b"a0b1c2d3e4f5g6h7i8j\xc3\xa9a0b1c2d3e4f5g6h7i8j9",
    ];
    let mut light = Scratch::new();
    let mut full = Scratch::new();
    full.force_full();
    for _ in 0..3 {
        for &subject in subjects {
            assert_eq!(
                search(&re, &mut light, subject, 0),
                search(&re, &mut full, subject, 0),
                "mismatch on {:?}",
                subject.escape_ascii().to_string()
            );
        }
    }
}

/// Fused 1-byte positive lookahead and 1-byte ASCII positive lookbehind in `Mode::NONE`, including
/// malformed UTF-8 sequences like `[b' ', 0x80]`.
#[test]
fn fused_one_byte_lookarounds_and_malformed_utf8() {
    let patterns = [
        r"(?<= )\w+(?= )",
        r"(?<= )(\w+)(?= )",
        r"(?<=a)\w*",
        r"(?<=a)b",
        r"(?<=a)[\x80]",
        r"(?=a)a",
        r"(?<=a)(?<=a)(?<=a)(?<=a)(?<=a)b",
        r"a?(?= )b|a(?=x)",
        r"a*(?<= )b",
    ];
    let subjects: &[&[u8]] = &[
        b"",
        b" ",
        b" a ",
        b"foo bar baz ",
        b" \x80abc ",
        b" \x80\x80abc ",
        b"a\x80",
        b"a\x80b",
        b"a\xe3\x81",
        b"\x80a",
        b"ab",
        b"aaaab",
        " 日本語 word 漢字 ".as_bytes(),
        b" \xc3\xa9word ",
    ];
    for pattern in patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for &subject in subjects {
            for (retries, stack) in [(10_000, 0), (0, 0), (1, 0), (5, 0), (40, 0), (10_000, 2)] {
                agree(&re, pattern, subject, retries, stack);
            }
        }
    }
}

/// Search prefilters (`next_start`, `next_start_of_line`, `can_jump`, `char_head_from`) on
/// non-ASCII UTF-8 and malformed UTF-8 texts.
#[test]
fn search_prefilters_utf8_and_malformed() {
    let patterns = [
        r"[0-9]{4}",
        r"[a-z]+[0-9]+",
        r"^foo",
        r"^[a-z]+\d",
        r"ababaaab|b?abab|a?b",
        r"(?:ax)?b",
        r"a[xy]b|zb",
        r"[ab].{1,3}z",
    ];
    let long_utf8 = format!(
        "{}\nfoo\n{}abc123\n{}2027\n{}axb\n{}aéz",
        "漢字かなカナ😀".repeat(40),
        "日本語テスト".repeat(40),
        "éàüöç".repeat(40),
        "あいう".repeat(20),
        "😀".repeat(20),
    );
    let malformed: Vec<Vec<u8>> = vec![
        b"\xc3axb".to_vec(),
        b"\xc3\x80\x80foo\n\xc3foo\n\xf0\x9f\nfoo".to_vec(),
        b"a\x80\x80x\xc3ab\xe3\x81abz".to_vec(),
        [&"漢字".repeat(30).into_bytes()[..], b"\xc3a0b\nfoo"].concat(),
    ];
    for pattern in patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        agree(&re, pattern, long_utf8.as_bytes(), 10_000, 0);
        for subject in &malformed {
            agree(&re, pattern, subject, 10_000, 0);
        }
    }
}

/// `Op::PushIfPeekNextLoop` (both `disjoint == true` and `disjoint == false`) and mixed-UTF-8
/// lazy loops (`lazy_run` + `PushLazy` returning to ASCII SIMD) and `rounds()` SIMD path.
#[test]
fn push_if_peek_next_loop_and_mixed_utf8_lazy_loops() {
    let peek_patterns = [
        // disjoint == true
        r"[a-z]+@",
        r"[a-z]*@",
        r"[^,]+,",
        r"\w+ ",
        r"([a-z]+)@([a-z]+)",
        // disjoint == false (ASCII-only and UTF-8 CClassNot)
        r"[a-z]+a",
        r"[a-z]*a",
        r"[^a]+b",
        r"[^z]+漢字",
        r"[^z]*漢字",
        r"[^z]+漢",
        r"[^z]+漢字x",
        r"[^ \t]+漢字",
        r"\w+a",
        r"(?:[a-z]+a)+x",
        // rounds() SIMD path
        r"\((?:[^()]|\g<0>)*\)",
    ];
    let long_ascii_at = format!("{}@{}", "a".repeat(80), "b".repeat(40));
    let long_comma = format!("{},", "x".repeat(80));
    let long_utf8_kanji = format!("{}漢字{}漢字x", "あéx".repeat(25), "ab".repeat(30));
    let long_parens = format!("({}({}){})", "a".repeat(40), "b".repeat(40), "c".repeat(40));
    let peek_subjects: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"@".to_vec(),
        b"a".to_vec(),
        b"aa".to_vec(),
        b"bbba".to_vec(),
        b"bbbabbba".to_vec(),
        b"bbbabbbaax".to_vec(),
        long_ascii_at.into_bytes(),
        long_comma.into_bytes(),
        long_utf8_kanji.into_bytes(),
        long_parens.into_bytes(),
        // Malformed UTF-8 and truncated trailing sequences
        b"abc\xe6\x80".to_vec(),
        b"a\xe6\x80\xe6\xbc\xa2\xe5\xad\x97".to_vec(),
        [&b"aaa"[..], "漢字".as_bytes(), &b"\xe6\x80"[..]].concat(),
        [
            &b"a"[..],
            "漢".as_bytes(),
            &b"\xe6\x80"[..],
            "漢字".as_bytes(),
        ]
        .concat(),
        [
            &"あ".repeat(20).into_bytes()[..],
            &b"\xf5\x80\x80\x80"[..],
            "漢字".as_bytes(),
        ]
        .concat(),
    ];
    for pattern in peek_patterns {
        for opt in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ] {
            let re = compile(pattern, opt).unwrap();
            for subject in &peek_subjects {
                for &(retries, stack) in &[
                    (10_000, 0),
                    (0, 0),
                    (1, 0),
                    (2, 0),
                    (5, 0),
                    (20, 0),
                    (10_000, 2),
                    (10_000, 5),
                ] {
                    agree(&re, pattern, subject, retries, stack);
                }
            }
        }
    }

    let lazy_patterns = [
        r".*?z",
        r"(?m:.*?)z",
        r".*?za",
        r".*?漢字",
        r"(?m:.*?)漢字",
        r"[^z]+?漢字",
        r"[^ \t]+?漢字",
        r"[^()]+?z",
        r"\w+?a",
        r"[a-z\u{e9}]+?z",
        r"(a+)+?z",
        r".*?$",
        r"(.*?)漢字",
    ];
    let lazy_subjects: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        "é".as_bytes().to_vec(),
        format!("é{}z", "a".repeat(200)).into_bytes(),
        format!("é{}za", "a".repeat(200)).into_bytes(),
        format!("é{}zb{}za", "a".repeat(50), "a".repeat(50)).into_bytes(),
        format!("{}z", "漢".repeat(80)).into_bytes(),
        format!("{}漢字", "あé😀abc".repeat(30)).into_bytes(),
        format!("{}漢字", "a漢b漢c漢".repeat(30)).into_bytes(),
        format!("{}y", "あ".repeat(80)).into_bytes(),
        // Malformed UTF-8 & truncated chars
        ["é".as_bytes(), &b"a".repeat(40)[..], &b"\xe6\x80"[..]].concat(),
        [&"あ".repeat(15).into_bytes()[..], &b"\x80\xf5z"[..]].concat(),
        [
            &"あ".repeat(15).into_bytes()[..],
            &b"\xe6\x80"[..],
            "漢字".as_bytes(),
        ]
        .concat(),
    ];
    for pattern in lazy_patterns {
        let re = compile(pattern, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for subject in &lazy_subjects {
            for &retries in &[0, 1, 2, 5, 10, 20, 50, 10_000] {
                agree(&re, pattern, subject, retries, 0);
            }
        }
    }
}

/// Anchored `Mode::SOME` fast path (`is_at_begin && mp.stack.has_kept()`) must not return a limit
/// error before the optimization pre-check (`exact`/`map`) confirms C would even make an attempt.
#[test]
fn anchored_some_with_missing_exact_does_not_hit_retry_limit() {
    let re = compile(
        r"\A(?i:[\x80-\x{ff}]{2,}?)(?:a*)*c",
        ONIG_OPTION_CAPTURE_GROUP,
    )
    .unwrap();
    let primer = compile(r"(?:a|b)+z", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let mut subject = "\u{e9}".repeat(60).into_bytes();
    subject.push(b',');
    subject.extend_from_slice("\u{e9}".repeat(20).as_bytes());

    let mut scratch = Scratch::new();
    // Populate kept stack on `scratch` so `is_at_begin && mp.stack.has_kept()` triggers.
    let _ = search(&primer, &mut scratch, b"aaaaaaaa", 0);
    scratch.set_retry_limit_in_match(40);
    scratch.set_retry_limit_in_search(500);
    scratch.set_match_stack_limit(50);

    for _ in 0..4 {
        assert_eq!(search(&re, &mut scratch, &subject, 0), Ok(None));
    }
}

/// Even when `match_at` runs with a small kept stack (`160` or shrunk to `50`) on a reused
/// `Scratch`, it must never fail `-15` where a fresh C search (`alloca` doubling `160 -> 320`)
/// succeeds; `force_full()` reproduces C's exact kept-stack `-15` for differential tests.
#[test]
fn kept_small_stack_never_fails_where_fresh_c_succeeds() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::{ONIGERR_MATCH_STACK_LIMIT_OVER, ONIG_OPTION_NOTBOL};

    let pat = format!("{}.*", "a?".repeat(322));
    let re = onig_new(
        pat.as_bytes(),
        ONIG_OPTION_CAPTURE_GROUP,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        0,
    )
    .unwrap();
    let primer = onig_new(
        b"a",
        ONIG_OPTION_CAPTURE_GROUP,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        0,
    )
    .unwrap();
    let mut sub = vec![b'a'; 322];
    sub.extend_from_slice("あ".repeat(40).as_bytes());

    for limit in [50u32, 200] {
        // Normal `MatchParam`: `ONIG_OPTION_NOTBOL` routes directly to `match_at` (bypassing
        // `one_pass`), and ADR-0006's kept-stack relaxation allows doubling `160 -> 320`.
        let mut mp = MatchParam::new();
        let mut region = Region::new();
        assert!(onig_search_with_param(
            &primer,
            b"a",
            0,
            1,
            Some(&mut region),
            ONIG_OPTION_NOTBOL,
            &mut mp,
        )
        .unwrap()
        .is_some());
        assert_eq!(mp.kept(), Some((160, 2)));
        mp.match_stack_limit = limit;
        // At start = 54, C needs 268 + 40 = 308 entries <= 320, so a fresh C search succeeds.
        let found = onig_search_with_param(
            &re,
            &sub,
            54,
            sub.len(),
            Some(&mut region),
            ONIG_OPTION_NOTBOL,
            &mut mp,
        )
        .unwrap();
        assert_eq!(found, Some(54));
        assert_eq!((region.beg[0], region.end[0]), (54, 442));

        // With `force_full()`, C's exact kept-stack rules apply, returning `-15`.
        let mut exact = MatchParam::new();
        exact.force_full();
        assert!(onig_search_with_param(
            &primer,
            b"a",
            0,
            1,
            Some(&mut region),
            ONIG_OPTION_NOTBOL,
            &mut exact,
        )
        .unwrap()
        .is_some());
        assert_eq!(exact.kept(), Some((160, 2)));
        exact.match_stack_limit = limit;
        assert_eq!(
            onig_search_with_param(
                &re,
                &sub,
                54,
                sub.len(),
                Some(&mut region),
                ONIG_OPTION_NOTBOL,
                &mut exact,
            ),
            Err(ONIGERR_MATCH_STACK_LIMIT_OVER)
        );
    }
}

/// What a called group has counted is kept in entries that C does not have. They must not bring a
/// search to the stack limit before C comes to it, and the limit must still hold.
#[test]
fn counts_in_called_groups_do_not_reach_the_stack_limit_before_c() {
    for pattern in [
        r"(?<x>(?:a|b){3})\g<x>*",
        r"(?<x>(?:a|b){3}(?:a|b){2})\g<x>*",
        r"(?<x>(?:a|b){2,3}?)\g<x>*",
        r"(?<y>(?:a|b){2}){0}(?<x>(?:\g<y>|c){2})\g<x>*",
    ] {
        let re = Regex::new(pattern.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for stack in [50, 400, 1_000] {
            for n in 0..400 {
                let subject = vec![b'a'; n];
                let [light, full] = [false, true].map(|is_full| {
                    let mut scratch = Scratch::new();
                    scratch.set_match_stack_limit(stack);
                    if is_full {
                        scratch.force_full();
                    }
                    search(&re, &mut scratch, &subject, 0)
                });
                if !matches!(full, Err(c) if is_limit(c)) {
                    assert_eq!(light, full, "{pattern}, {n} bytes, limit {stack}");
                }
            }
            let mut scratch = Scratch::new();
            scratch.set_match_stack_limit(stack);
            assert_eq!(
                search(&re, &mut scratch, &[b'a'; 20_000], 0),
                Err(ONIGERR_MATCH_STACK_LIMIT_OVER),
                "{pattern}, limit {stack}"
            );
        }
    }
}

/// Regression for resetting `before = usize::MAX` on every `Mode::KNOWN` backtrack so forward
/// backtrack targets `to.0 >= known.from` are checked in `known` and push `FAILED`.
#[test]
fn known_mode_memoizes_forward_backtrack_targets() {
    let pat = "a[aあ-ん]{1,3}{2,}?+\\z";
    let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();

    for n in [35usize, 200] {
        let mut subject = "a".repeat(n);
        subject.push('\r');
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(5000);
        for _ in 0..3 {
            assert_eq!(
                search(&re, &mut scratch, subject.as_bytes(), 0),
                Ok(None),
                "n={n}"
            );
        }
    }

    // Agree with unlimited `force_full()` on inputs where full finishes cleanly (both miss and match).
    for subject in [
        format!("{}\r", "a".repeat(12)),
        format!("{}\r", "a".repeat(15)),
        "a".repeat(12),
        "a".repeat(35),
    ] {
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(5000);
        let mut full = Scratch::new();
        full.force_full();
        full.set_retry_limit_in_match(u64::MAX);
        assert_eq!(
            search(&re, &mut light, subject.as_bytes(), 0),
            search(&re, &mut full, subject.as_bytes(), 0),
            "mismatch on len={}",
            subject.len()
        );
    }
}

/// Regression for `Op::PushSet | Op::PushMem` fused `Op::Str2` self-loop (`before = i + 1`)
/// in `Mode::KNOWN`.
#[test]
fn known_mode_memoizes_fused_push_set_str2_loop() {
    let re = compile("(?:(?:ab)+)+c", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for n in [35usize, 200] {
        let miss = format!("{}d", "ab".repeat(n));
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(5000);
        for _ in 0..3 {
            assert_eq!(search(&re, &mut scratch, miss.as_bytes(), 0), Ok(None));
        }
        let hit = format!("{}c", "ab".repeat(n));
        assert_eq!(
            search(&re, &mut scratch, hit.as_bytes(), 0),
            Ok(Some(vec![Some((0, hit.len()))]))
        );
    }
    agree(&re, "(?:(?:ab)+)+c", b"ababababababababd", 10_000, 0);
    agree(&re, "(?:(?:ab)+)+c", b"ababababababababc", 10_000, 0);
}

/// Regression for `Op::AnyCharStarPeekNext | Op::AnyCharMlStarPeekNext` single-step memoization
/// in `Mode::KNOWN`.
#[test]
fn known_mode_memoizes_anychar_star_peek_next() {
    for (pat, opts) in [
        ("(?:.*a)+b", ONIG_OPTION_CAPTURE_GROUP),
        (
            "(?:.*a)+b",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
    ] {
        let re = compile(pat, opts).unwrap();
        let miss = format!("{}c", "a".repeat(2000));
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(5000);
        for _ in 0..3 {
            assert_eq!(search(&re, &mut scratch, miss.as_bytes(), 0), Ok(None));
        }
        let hit = format!("{}b", "a".repeat(2000));
        assert_eq!(
            search(&re, &mut scratch, hit.as_bytes(), 0),
            Ok(Some(vec![Some((0, hit.len()))]))
        );
    }

    // Newline and truncated UTF-8 edge cases under `Mode::KNOWN` must match `force_full()`.
    let edge_patterns: &[(&str, u32)] = &[
        ("(?:.*a)+b", ONIG_OPTION_CAPTURE_GROUP),
        (
            "(?:.*a)+b",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
        ("(?:.*\\n)+b", ONIG_OPTION_CAPTURE_GROUP),
        ("(?:.*漢字)+b", ONIG_OPTION_CAPTURE_GROUP),
        (
            "(?:.*漢字)+b",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MULTILINE,
        ),
    ];
    let edge_subjects: Vec<Vec<u8>> = vec![
        format!("{}\n{}c", "a".repeat(12), "a".repeat(12)).into_bytes(),
        format!("{}\n{}b", "a".repeat(12), "a".repeat(12)).into_bytes(),
        [&b"a".repeat(12)[..], b"\xe6"].concat(),
        [&b"a".repeat(12)[..], "漢字b".as_bytes()].concat(),
        [&b"\n".repeat(12)[..], b"c"].concat(),
        [&b"\n".repeat(12)[..], b"b"].concat(),
        ["漢字".repeat(8).as_bytes(), b"\xe6"].concat(),
        ["漢字".repeat(8).as_bytes(), b"b"].concat(),
    ];
    for &(pat, opts) in edge_patterns {
        let re = compile(pat, opts).unwrap();
        for subject in &edge_subjects {
            let mut light = Scratch::new();
            light.set_retry_limit_in_match(5000);
            let mut full = Scratch::new();
            full.force_full();
            full.set_retry_limit_in_match(u64::MAX);
            assert_eq!(
                search(&re, &mut light, subject, 0),
                search(&re, &mut full, subject, 0),
                "{pat} (opts={opts}) on {:?}",
                subject.escape_ascii().to_string()
            );
        }
    }
}

/// Regression for accumulating `prefix_returns` into `light.search_retries` when `Mode::KNOWN`
/// exits an attempt, so `retry_limit_in_search` still triggers `-18` across attempts.
#[test]
fn known_mode_accounts_prefix_returns_in_search_retry_limit() {
    // `(?:a|aa){2,4}` uses `Repeat`/`RepeatInc`, forcing `known.from > 0`, while `(?:b+)+c` is
    // memoized and triggers `OFTEN` -> `Mode::KNOWN` on the first block.
    let re = compile("(?:a|aa){2,4}(?:b+)+c", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let block = format!("aaaa{}x", "b".repeat(30));
    let subject = block.repeat(30);

    let mut light = Scratch::new();
    light.set_retry_limit_in_match(10_000);
    light.set_retry_limit_in_search(50);

    let mut full = Scratch::new();
    full.force_full();
    full.set_retry_limit_in_match(10_000);
    full.set_retry_limit_in_search(50);

    assert_eq!(
        search(&re, &mut light, subject.as_bytes(), 0),
        Err(ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER)
    );
    assert_eq!(
        search(&re, &mut full, subject.as_bytes(), 0),
        Err(ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER)
    );
}

/// Loops that go on to the end of the text from each start, and fail there, do not take a time that is the
/// square of its length, where C comes to a limit: the light matcher does not count all that C goes back
/// to, unless the limits are low for the text.
#[test]
fn what_fails_far_from_each_start_is_bounded_by_the_limits() {
    let time = std::time::Instant::now();
    for pattern in [
        r"(a)+x",
        r"(a)+?x",
        r"(a){2,}?[xy]",
        r"(?:a|b)*\zx",
        r"(?:a|b)+x",
        r"(?:a|b){2,}?[xy]",
    ] {
        let re = compile(pattern, 0).unwrap();
        // 1,000 times what the limits allow, and more, if they are not kept
        let text = format!("{}\r", "a".repeat(200_000));
        for (in_match, in_search) in [(5_000, 0), (10_000_000, 1_000_000)] {
            let mut scratch = Scratch::new();
            scratch.set_retry_limit_in_match(in_match);
            scratch.set_retry_limit_in_search(in_search);
            let got = search(&re, &mut scratch, text.as_bytes(), 0);
            assert!(
                got == Ok(None) || matches!(got, Err(e) if is_limit(e)),
                "{pattern}: {got:?}"
            );
        }
        // and none that C does not come to, on both sides of where it starts to count
        for (n, retries) in [
            (40, 60),
            (40, 40),
            (40, 41),
            (300, 300),
            (300, 301),
            (300, 5_000),
        ] {
            agree(
                &re,
                pattern,
                format!("{}\r", "a".repeat(n)).as_bytes(),
                retries,
                0,
            );
        }
    }
    let time = time.elapsed();
    assert!(time < std::time::Duration::from_secs(20), "{time:?}");

    // What `Mode::KNOWN` does not remember goes back to what it knows to fail, from each start.
    let re = compile(r"(?>a+?)+(a)??", ONIG_OPTION_FIND_LONGEST).unwrap();
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(10_000_000);
    scratch.set_retry_limit_in_search(20_000);
    assert_eq!(
        search(&re, &mut scratch, "a".repeat(2_000).as_bytes(), 0),
        Err(ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER)
    );
}

/// Loops before what `Mode::KNOWN` remembers are gone through again and again: each place that they pass
/// counts, as it does in C.
#[test]
fn loops_before_what_is_remembered_are_bounded_by_the_limits() {
    let time = std::time::Instant::now();
    for pattern in [
        r"(?:a{1,30000}?b|a)+c.*d",
        r"(?:a{3,30000}?b|a)+c.*d",
        r"(?:(a{1,30000}?)b|a){1,9000}c.*d",
        r"(?:a+?b|a){1,9000}c.*d",
        r"(?:(a+?)b|a){1,9000}c.*d",
        r"(?:[aあ]+?b|[aあ]){1,9000}c.*d",
        r"(?:a{2,9000}b|a){1,9000}c.*d",
        r"(?:[aあ]{2,9000}b|[aあ]){1,9000}c.*d",
    ] {
        let re = compile(pattern, 0).unwrap();
        for text in ["a".repeat(8_000), "あ".repeat(8_000)] {
            for (in_match, in_search) in [(5_000, 0), (10_000_000, 1_000_000)] {
                let mut scratch = Scratch::new();
                scratch.set_retry_limit_in_match(in_match);
                scratch.set_retry_limit_in_search(in_search);
                let got = search(&re, &mut scratch, text.as_bytes(), 0);
                assert!(
                    got == Ok(None) || matches!(got, Err(e) if is_limit(e)),
                    "{pattern}: {got:?}"
                );
            }
        }
        for n in [5, 20, 60] {
            for tail in ["", "b", "cd", "bacad", "bcad"] {
                for retries in [60, 300, 1_000, 5_000] {
                    agree(
                        &re,
                        pattern,
                        format!("{}{tail}", "a".repeat(n)).as_bytes(),
                        retries,
                        0,
                    );
                }
            }
        }
    }
    let time = time.elapsed();
    assert!(time < std::time::Duration::from_secs(20), "{time:?}");
}

/// What one attempt has remembered is not there for the next, where it depends on a group.
#[test]
fn what_is_remembered_for_one_attempt_is_forgotten() {
    // The attempt at the first `a` goes back often, and finds that `\1x` fails at the last `b`. For the
    // next one, whose group is `b`, it does not.
    for n in [12, 18, 40, 200] {
        let re = compile(r"(.)(?:a|aa|b)+\1x", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let text = format!("ab{}bx", "a".repeat(n));
        let mut scratch = Scratch::new();
        let got = search(&re, &mut scratch, text.as_bytes(), 0)
            .unwrap()
            .unwrap();
        assert_eq!(got[0], Some((1, n + 4)), "{n}");
    }
}

/// Regression for `Known::max_s`: truncated UTF-8 advancing `s > str.len()` (`[^a]` / `\W`)
/// inside `Mode::KNOWN` must not read stale failed bits left by a longer prior search on the
/// same `Scratch`.
#[test]
fn known_mode_truncated_utf8_ignores_stale_bits_from_longer_search() {
    let primer = compile("(?:b+)+c", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_miss = format!("{}d", "b".repeat(250));

    let cases: &[(&str, u8)] = &[
        ("(?:b+)+c|(?:b+)+(?:[^a])+", 0xf0),
        (r"(?:b+)+c|(?:b+)+(?:\W)+", 0xd7),
    ];
    for &(pat, trail) in cases {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for n in 10..=15 {
            let mut short_subject = vec![b'b'; n];
            short_subject.push(trail);

            let mut light = Scratch::new();
            light.set_retry_limit_in_match(10_000);
            // Fill `Known::bits` with failed bits well past `short_subject.len()`.
            assert_eq!(
                search(&primer, &mut light, long_miss.as_bytes(), 0),
                Ok(None)
            );

            let mut full = Scratch::new();
            full.force_full();
            full.set_retry_limit_in_match(u64::MAX);

            let got = search(&re, &mut light, &short_subject, 0);
            let want = search(&re, &mut full, &short_subject, 0);
            assert_eq!(got, want, "{pat} n={n}");
            assert!(
                matches!(got, Ok(Some(_))),
                "expected match past truncated UTF-8 for {pat} n={n}, got {got:?}"
            );
        }
    }

    // Positions `s > str.len()` after truncated UTF-8 (`[^a]` on `0xf0`) must still be memoized
    // in `Mode::KNOWN` so trailing empty alternations cannot blow up exponentially.
    let pat = format!("(?:b+)+[^a]{}c", "(?:|)".repeat(30));
    let re = compile(&pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let mut subject = vec![b'b'; 20];
    subject.push(0xf0);
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(5000);
    for _ in 0..3 {
        assert_eq!(search(&re, &mut scratch, &subject, 0), Ok(None));
    }
}

/// Truncated UTF-8 (`[^a]` / `\W`) can advance `s` past `str.len()`. `Known::is_failed` and
/// `Known::mark_failed` must handle `s > str.len()` cleanly under `FIND_LONGEST` as well.
#[test]
fn known_max_s_truncated_utf8_no_stale_words() {
    let primer = compile(r"(?:a|aa)+z", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_miss = [b'a'; 60];

    let patterns = [
        r"(?:a|aa)+x|(?:a|aa)+[^a](?:b|bb)*",
        r"(?:a|aa)+x|(?:a|aa)+\W(?:b|bb)*",
        r"(?:[^a]|[^a][^a])+b",
        r"(?:\W|\W\W)+b",
        r"(?:[^a]|[^a][^a])+",
    ];
    let subjects: &[&[u8]] = &[
        b"aaaaaaaaaaaa\xf0",
        b"aaaaaaaaaaaa\xe3\x81",
        b"aaaaaaaaaaaa\xc3",
        b"xxxxxxxxxxxx\xf0",
        b"xxxxxxxxxxxx\xe3\x81",
        b"xxxxxxxxxxxx\xc3",
        b"\xf0",
    ];
    for pat in patterns {
        for opt in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ] {
            let re = compile(pat, opt).unwrap();
            for &sub in subjects {
                let mut light = Scratch::new();
                assert_eq!(search(&primer, &mut light, &long_miss, 0), Ok(None));
                let mut full = Scratch::new();
                full.force_full();
                full.set_retry_limit_in_match(100_000);
                let got = search(&re, &mut light, sub, 0);
                let want = search(&re, &mut full, sub, 0);
                assert_eq!(
                    got,
                    want,
                    "stale Known::bits mismatch for {pat} opt={opt:x} on {:?}",
                    sub.escape_ascii().to_string()
                );
                agree(&re, pat, sub, 10_000, 0);
            }
        }
    }
}

/// Fused backref loops (`Push` and `PushIfPeekNext` with `*c != pat` and `*c == pat`), single-byte
/// `Backref1` fast path, and backrefs capturing truncated UTF-8 at EOF.
#[test]
fn backref_push_if_peek_next_and_truncated_utf8() {
    let patterns = [
        r"(a+)\1+b",
        r"(a+)\1+a",
        r"(a+)\1*b",
        r"(a+)\1*a",
        r"(a)\1+b",
        r"(a)\1+a",
        r"(ab|a)+\1+a",
        r"(ab|a)+\1+b",
        r"([ab]+)\1+a",
        r"([ab]+)\1+b",
        r"([ab]+)\1+c",
        r"(a+)(b+)\2+a",
        r"(a+)(b+)\2+b",
        r"(a+)(b+)(c+)\3+c",
        r"(a+)(b+)(c+)\3+d",
        r"([^a])\1+b",
        r"([^a])\1+a",
        r"([^a])\1*\x00",
        r"([^a]+)\1+b",
        r"(\W)\1+b",
        r"(\W)\1*\x00",
    ];
    let a20 = "a".repeat(20);
    let a20b = format!("{a20}b");
    let a20a = format!("{a20}a");
    let ab_long = "ababababababababab".to_string();
    let subjects: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"a".to_vec(),
        b"aa".to_vec(),
        b"aaa".to_vec(),
        b"aaab".to_vec(),
        b"aaaaab".to_vec(),
        a20.into_bytes(),
        a20b.into_bytes(),
        a20a.into_bytes(),
        b"ababa".to_vec(),
        b"ababab".to_vec(),
        b"abababc".to_vec(),
        ab_long.into_bytes(),
        b"aaabbbbbbba".to_vec(),
        b"aaabbbbbbb".to_vec(),
        b"aabbbccccccd".to_vec(),
        b"aabbbccccccc".to_vec(),
        // Truncated UTF-8 at EOF
        b"\xf0".to_vec(),
        b"b\xf0".to_vec(),
        b"\x00\x00\x00\x00\xf0".to_vec(),
        b"x\xe3\x81".to_vec(),
        b"\xc3\xc3b".to_vec(),
        b"\xc3\xc3\xc3".to_vec(),
        b"\xf0\x00\x00\x00\xf0".to_vec(),
    ];
    for pat in patterns {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for sub in &subjects {
            for &(retries, stack) in &[
                (10_000, 0),
                (0, 0),
                (1, 0),
                (2, 0),
                (5, 0),
                (20, 0),
                (10_000, 160),
            ] {
                agree(&re, pat, sub, retries, stack);
            }
        }
    }

    // `unmem-backref-20` exact match/mismatch sweep across lengths.
    let re = compile(r"(a+)\1+b", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for n in 0..=22 {
        let miss = vec![b'a'; n];
        let mut hit = miss.clone();
        hit.push(b'b');
        agree(&re, r"(a+)\1+b", &miss, 100_000, 0);
        agree(&re, r"(a+)\1+b", &hit, 100_000, 0);
    }
}

/// `ONIG_OPTION_FIND_LONGEST` in `one_pass` (`Mode::ALL` with `num_mem > 0` via `Work::best_mem`
/// and `Mode::KNOWN`), covering captures, leftmost-first tie-breaking, nested groups, lazy loops,
/// fixed-group (`per_attempt`) and mutated-group backrefs, lookbehinds, recursion, and ASCII.
#[test]
fn find_longest_captures_and_known() {
    let patterns = [
        r"(a|aa)+b",
        r"(aa|a)+b",
        r"(a|ab)+",
        r"(ab|a)+",
        r"((a|aa)+)b",
        r"(a|aa)+(b)",
        r"(?:(a)a|(aa))(?:b|bb)+c",
        r"(b)|(a|aa)+",
        r"(a|aa)+|(b)",
        r"(a|aa)+?",
        r"(a|aa)+?b",
        r"(a+?)(a+)",
        r"((a)|(aa))+b",
        r"((a|b)(a|ab))+",
        r"((a+)(a+))+b",
        r"([ab])(?:a|aa|\1)+c",
        r"(.)(?:a|aa|\1)+b",
        r"(a+)\1+b",
        r"(a|aa)+\1",
        r"(?<=a)(b|bb)+c",
        r"(a|aa)+(?<=a)(b|bb)+c",
        r"(?<n>\((?:[^()]|\g<n>)*\))",
    ];
    let a18 = "a".repeat(18);
    let a18b = format!("{a18}b");
    let ba16 = format!("b{}", "a".repeat(16));
    let ba16c = format!("b{}c", "a".repeat(16));
    let aba16c = format!("ab{}c", "a".repeat(16));
    let aab14c = format!("aa{}c", "b".repeat(14));
    let subjects: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"a".to_vec(),
        b"aa".to_vec(),
        b"aaa".to_vec(),
        b"aaaa".to_vec(),
        b"aaab".to_vec(),
        b"abab".to_vec(),
        b"ababa".to_vec(),
        b"xaaabxaaaab".to_vec(),
        a18.into_bytes(),
        a18b.into_bytes(),
        ba16.into_bytes(),
        ba16c.into_bytes(),
        aba16c.into_bytes(),
        aab14c.into_bytes(),
        b"a((b)(c))(((d)))".to_vec(),
        b"a\xc3\xa9aaab".to_vec(),
        b"abbbbbbbbbbbbc".to_vec(),
    ];
    let opts = ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST;
    for pat in patterns {
        let re = compile(pat, opts).unwrap();
        for sub in &subjects {
            for &(retries, stack) in &[(10_000, 0), (50, 0), (10_000, 200)] {
                agree(&re, pat, sub, retries, stack);
            }
        }
    }

    // `unmem-longest-18` (and longer) must finish linearly in `Mode::KNOWN` without hitting C's
    // retry limit.
    let re = compile(r"(a|aa)+b", opts).unwrap();
    let long_miss = [b'a'; 40];
    let mut long_hit = vec![b'a'; 40];
    long_hit.push(b'b');
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(500);
    assert_eq!(search(&re, &mut scratch, &long_miss, 0), Ok(None));
    assert_eq!(
        search(&re, &mut scratch, &long_hit, 0),
        Ok(Some(vec![Some((0, 41)), Some((39, 40))]))
    );

    // Explicit `Encoding::Ascii` check for `FIND_LONGEST` + `Mode::KNOWN` with captures.
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    let re_ascii = onig_new(b"(a|aa)+b", opts, Encoding::Ascii, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
    let mut light_mp = MatchParam::new();
    let mut full_mp = MatchParam::new();
    full_mp.force_full();
    let mut r1 = Region::new();
    let mut r2 = Region::new();
    let warm = [b'z'; 300];
    let _ = onig_search_with_param(
        &re_ascii,
        &warm,
        0,
        warm.len(),
        Some(&mut r1),
        0,
        &mut light_mp,
    );
    for sub in [
        &b"aaaaaaaaaa"[..],
        &b"xaaaaaaaaaab"[..],
        &b"aaabaaaaaab"[..],
    ] {
        let a = onig_search_with_param(
            &re_ascii,
            sub,
            0,
            sub.len(),
            Some(&mut r1),
            0,
            &mut light_mp,
        );
        let b =
            onig_search_with_param(&re_ascii, sub, 0, sub.len(), Some(&mut r2), 0, &mut full_mp);
        assert_eq!(a, b);
        assert_eq!(
            (r1.beg.clone(), r1.end.clone()),
            (r2.beg.clone(), r2.end.clone())
        );
    }
}

/// Nested capture groups up to 256 (`all_groups_set` + deferred `region.clear()` + tight
/// `MemStart`/`MemEnd` loops) and 257 (`> 256` fallback): match, mismatch clearing every slot to
/// `ONIG_REGION_NOTPOS`, out-of-range, error paths, anchors, and `MemStartPush`/`MemEnd` jumps.
#[test]
fn nested_many_groups_match_mismatch_and_boundaries() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::{
        ONIGERR_INVALID_WIDE_CHAR_VALUE, ONIG_OPTION_CHECK_VALIDITY_OF_STRING, ONIG_OPTION_NONE,
        ONIG_REGION_NOTPOS,
    };

    const NOTPOS: isize = ONIG_REGION_NOTPOS as isize;
    let check_all_notpos = |r: &Region, n: usize, ctx: &str| {
        assert_eq!(r.num_regs(), n + 1, "{ctx}");
        assert!(r.beg.iter().all(|&b| b == NOTPOS), "{ctx}: beg={:?}", r.beg);
        assert!(r.end.iter().all(|&e| e == NOTPOS), "{ctx}: end={:?}", r.end);
    };

    for n in [1, 7, 8, 63, 64, 65, 160, 255, 256, 257] {
        let pat = format!("{}a{}", "(".repeat(n), ")".repeat(n));
        let re = onig_new(
            pat.as_bytes(),
            ONIG_OPTION_CAPTURE_GROUP,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        let mut light_mp = MatchParam::new();
        let mut full_mp = MatchParam::new();
        full_mp.force_full();
        let mut r1 = Region::new();
        let mut r2 = Region::new();

        // Warm up one_pass on a > SHORT subject.
        let long_miss = [b'z'; 300];
        assert_eq!(
            onig_search_with_param(
                &re,
                &long_miss,
                0,
                long_miss.len(),
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp,
            ),
            Ok(None)
        );
        check_all_notpos(&r1, n, &format!("n={n} warm miss"));

        // Match, then overwrite on a different offset, then mismatch (reusing `r1`).
        for &(subject, expected) in &[(&b"xxayy"[..], Some(2usize)), (&b"a"[..], Some(0))] {
            let a = onig_search_with_param(
                &re,
                subject,
                0,
                subject.len(),
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp,
            );
            let b = onig_search_with_param(
                &re,
                subject,
                0,
                subject.len(),
                Some(&mut r2),
                ONIG_OPTION_NONE,
                &mut full_mp,
            );
            assert_eq!(a, Ok(expected), "n={n} match");
            assert_eq!(a, b, "n={n} match vs full");
            assert_eq!((&r1.beg, &r1.end), (&r2.beg, &r2.end), "n={n} spans");
            let pos = expected.unwrap() as isize;
            assert!(r1.beg.iter().all(|&x| x == pos));
            assert!(r1.end.iter().all(|&x| x == pos + 1));
        }

        // Mismatch immediately after match must clear all n+1 slots to NOTPOS.
        assert_eq!(
            onig_search_with_param(
                &re,
                b"zzz",
                0,
                3,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(None)
        );
        check_all_notpos(&r1, n, &format!("n={n} miss after match"));

        // Re-populate r1, then check out-of-range, backward search, partial range, and invalid UTF-8.
        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxa",
                0,
                3,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(Some(2))
        );
        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxa",
                4,
                3,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(None)
        );
        check_all_notpos(&r1, n, &format!("n={n} out of range"));

        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxa",
                0,
                3,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(Some(2))
        );
        assert_eq!(
            onig_search_with_param(
                &re,
                b"\x80a",
                0,
                2,
                Some(&mut r1),
                ONIG_OPTION_CHECK_VALIDITY_OF_STRING,
                &mut light_mp,
            ),
            Err(ONIGERR_INVALID_WIDE_CHAR_VALUE)
        );
        check_all_notpos(&r1, n, &format!("n={n} invalid utf8 error"));

        // Backward search match & mismatch.
        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxa",
                3,
                0,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(Some(2))
        );
        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxx",
                3,
                0,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(None)
        );
        check_all_notpos(&r1, n, &format!("n={n} backward miss"));

        // Partial forward range (match then mismatch).
        assert_eq!(
            onig_search_with_param(
                &re,
                b"axb",
                0,
                2,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(Some(0))
        );
        assert_eq!(
            onig_search_with_param(
                &re,
                b"xxa",
                0,
                2,
                Some(&mut r1),
                ONIG_OPTION_NONE,
                &mut light_mp
            ),
            Ok(None)
        );
        check_all_notpos(&r1, n, &format!("n={n} partial range miss"));
    }

    // Anchored 160-group patterns (`\A`, `\z`, `$`), map-optimized 160-group, optional group
    // (must NOT skip clear), and consecutive `MemStartPush` / `MemEnd` with fused jumps.
    let open160 = "(".repeat(160);
    let close160 = ")".repeat(160);
    let anchored_pats = [
        format!(r"\A{open160}a{close160}"),
        format!(r"{open160}a{close160}\z"),
        format!(r"{open160}a{close160}$"),
        format!(r"{open160}[ab]{close160}"),
        format!(r"{open160}a{close160}(b)?"),
        format!(r"(?:{open160}a{close160}|c)d"),
        format!(r"{open160}a{close160}+"),
        format!(r"(?:{open160}a{close160})+x"),
    ];
    let subjects: &[&[u8]] = &[
        b"a", b"ab", b"xxa", b"xxa\n", b"xxab", b"xxad", b"xxcd", b"aaax", b"zzz", b"",
    ];
    for pat in &anchored_pats {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut light = Scratch::new();
        let mut full = Scratch::new();
        full.force_full();
        for &subject in subjects {
            let got = search(&re, &mut light, subject, 0);
            let want = search(&re, &mut full, subject, 0);
            assert_eq!(
                got,
                want,
                "mismatch for len={} on {:?}",
                pat.len(),
                subject.escape_ascii().to_string()
            );
            if got == Ok(None) {
                for i in 0..light.len() {
                    assert_eq!(light.span(i), None, "stale span at group {i}");
                }
            }
        }
    }
}

/// Regression for forward-only choice DAGs in `Mode::KNOWN` (`a?^n .*[bc]c` from `stack_diff.py`):
/// without memoizing forward choice points (`PushStr1`, `Push`, `PushSet`, etc.), `a?^639 .*[bc]c`
/// re-walks the unmemoized forward chain O(n) times per `(i, s)` state (O(n^3) per search).
#[test]
fn known_mode_memoizes_forward_choice_dags() {
    for (groups, n) in [(0, 155), (0, 315), (25, 315), (0, 639)] {
        let pat = format!("{}{}.*[bc]c", "()".repeat(groups), "a?".repeat(n));
        let re = compile(&pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let miss = format!("{}c", "a".repeat(n));
        let hit = format!("{}bc", "a".repeat(n));

        let mut light = Scratch::new();
        light.set_retry_limit_in_match(100_000);
        // Repeat so the regex is warm and runs `Mode::ALL` -> `OFTEN` -> `Mode::KNOWN`.
        for _ in 0..3 {
            assert_eq!(
                search(&re, &mut light, miss.as_bytes(), 0),
                Ok(None),
                "groups={groups} n={n} miss"
            );
            let got = search(&re, &mut light, hit.as_bytes(), 0);
            assert_eq!(
                got.as_ref()
                    .ok()
                    .and_then(|o| o.as_ref())
                    .and_then(|v| v[0]),
                Some((0, n + 2)),
                "groups={groups} n={n} hit"
            );
        }
    }

    // Small forward DAGs with `Push`, `PushSet`, `PushLazy`, `PushTable`, `RepeatOne` (finite):
    // check exact agreement with the full matcher across warm `Mode::KNOWN` searches.
    let small_cases = [
        (
            format!("{}.*[bc]c", "a?".repeat(18)),
            format!("{}c", "a".repeat(18)),
        ),
        (
            format!("{}.*[bc]c", "a?".repeat(18)),
            format!("{}bc", "a".repeat(18)),
        ),
        (
            format!("{}.*?z", "(?:a|aa)".repeat(16)),
            format!("{}x", "a".repeat(20)),
        ),
        (
            format!("{}z", "[ab]{0,3}".repeat(14)),
            format!("{}x", "a".repeat(20)),
        ),
    ];
    for (pat, sub) in &small_cases {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(100_000);
        let mut full = Scratch::new();
        full.force_full();
        full.set_retry_limit_in_match(u64::MAX);
        for _ in 0..3 {
            assert_eq!(
                search(&re, &mut light, sub.as_bytes(), 0),
                search(&re, &mut full, sub.as_bytes(), 0),
                "{pat}"
            );
        }
    }
}

/// Regression for unbounded `Op::RepeatOne` (`upper == i32::MAX`) in `Mode::KNOWN`:
/// 1. `compute_known_from` admits unbounded `RepeatOne` (and its dead paired `RepeatInc`), keeping
///    nested `(?:[ae]{2,})+z` linear even when `'z'` is present (not bypassed by `exact_search`).
/// 2. Uses slot `i + 1` for the post-`lower` continuation so failing entry `(i, s)` due to
///    `n < lower` cannot poison a later match that reaches `s` after consuming `lower` chars.
#[test]
fn known_mode_repeat_one_unbounded_no_aliasing() {
    // Nested unbounded `RepeatOne` (`{11,}`, strictly above `QUANTIFIER_EXPAND_LIMIT_SIZE = 10`)
    // with `'z'` present so `exact_search` cannot skip the attempt: must finish in linear time
    // without hitting `retry_limit_in_match`.
    let nested = compile("(?:[ae]{11,})+z", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let lengths: &[usize] = if cfg!(miri) {
        &[60]
    } else {
        &[300, 1_000, 2_000, 4_000, 8_000]
    };
    let mut light = Scratch::new();
    light.set_retry_limit_in_match(10_000);
    for &n in lengths {
        let long_miss = format!("{}xz", "a".repeat(n));
        for _ in 0..3 {
            assert_eq!(
                search(&nested, &mut light, long_miss.as_bytes(), 0),
                Ok(None),
                "n={n}"
            );
        }
    }
    // Bounded `RepeatOne` stays outside `known.from` and agrees with the full matcher.
    let bounded = compile("(?:[ae]{11,20})+z", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for sub in [
        &b"aaaaaaaaaaaaz"[..],
        b"aaaaaaaaaaaaaaaaaaaaaxz",
        b"aeaeaeaeaeaez",
    ] {
        agree(&bounded, "(?:[ae]{11,20})+z", sub, 10_000, 0);
    }

    // Entry at `s = 31` has only 2 `'a'`s (`< 11`), failing `RepeatOne` at `(i, 31)`.
    // Backtracking to the empty branch consumes 11 `'a'`s from `s = 20` to `s = 31` and must then
    // match the remaining 2 `'a'`s + `'b'` via slot `(i + 1, 31)`.
    let alias_pat = "(?:c+)+z|c+(?:aaaaaaaaaaa(?:x|)|)[ae]{11,}b";
    let re = compile(alias_pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let subject = format!("{}aaaaaaaaaaaaab{}z", "c".repeat(20), "d".repeat(260));
    let mut light = Scratch::new();
    light.set_retry_limit_in_match(100_000);
    let mut full = Scratch::new();
    full.force_full();
    full.set_retry_limit_in_match(u64::MAX);
    for _ in 0..3 {
        let got = search(&re, &mut light, subject.as_bytes(), 0);
        let want = search(&re, &mut full, subject.as_bytes(), 0);
        assert_eq!(
            got.as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .and_then(|v| v[0]),
            Some((0, 34))
        );
        assert_eq!(got, want);
    }
}

/// Regression for quadratic time in `Mode::KNOWN` with `per_attempt` fixed-prefix backreferences
/// (reusing `Known::bits` across identical captured group bytes, and bounding changing-group misses
/// via strict power-of-two C-retry lower bounds), plus dirty-only `Known::start` clearing across
/// shrinking/growing subjects.
#[test]
fn known_mode_per_attempt_linear_and_bounded() {
    use oniguruma_rs::types::ONIGERR_RETRY_LIMIT_IN_MATCH_OVER;

    // 1. Identical fixed group text across attempts: `(a)(?:\1|\1\1)+[bc]` must scale linearly and
    //    return the true mismatch without hitting a limit.
    let re_a = compile(r"(a)(?:\1|\1\1)+[bc]", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let re_dot = compile(r"(.)(?:\1|\1\1)+[bc]", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let lens: &[usize] = if cfg!(miri) {
        &[60]
    } else {
        &[1_000, 2_000, 4_000, 8_000]
    };
    let mut scratch = Scratch::new();
    for &n in lens {
        let sub_a = vec![b'a'; n];
        assert_eq!(search(&re_a, &mut scratch, &sub_a, 0), Ok(None), "a n={n}");
        assert_eq!(
            search(&re_dot, &mut scratch, &sub_a, 0),
            Ok(None),
            "dot n={n}"
        );
        let sub_ab = format!("{}c", "ab".repeat(n / 2));
        assert_eq!(
            search(&re_dot, &mut scratch, sub_ab.as_bytes(), 0),
            Ok(None),
            "ab n={n}"
        );
    }

    // 2. Changing fixed group text on every attempt: `(..)(?:.|..)+\1[xy]` on distinct 2-byte
    //    pairs + `'x'` must remain bounded (returning `-17`, matching C's limit error, in ms).
    let re_pair = compile(r"(..)(?:.|..)+\1[xy]", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let make_distinct = |n: usize| -> Vec<u8> {
        let mut out = Vec::with_capacity(n + 1);
        let alpha: Vec<u8> = (0x21u8..=0x7d)
            .filter(|&b| b != b'x' && b != b'y')
            .collect();
        let mut k = 0usize;
        while out.len() + 2 <= n {
            out.push(alpha[(k / alpha.len()) % alpha.len()]);
            out.push(alpha[k % alpha.len()]);
            k += 1;
        }
        out.push(b'x');
        out
    };
    if !cfg!(miri) {
        for &n in &[1_000usize, 2_000, 4_000, 8_000] {
            let sub = make_distinct(n);
            for rm in [5_000u64, 10_000_000] {
                let mut s = Scratch::new();
                s.set_retry_limit_in_match(rm);
                let got = search(&re_pair, &mut s, &sub, 0);
                assert!(
                    got == Ok(None) || got == Err(ONIGERR_RETRY_LIMIT_IN_MATCH_OVER),
                    "pair n={n} rm={rm}: {got:?}"
                );
            }
        }
    }

    // 3. Correctness when fixed group text changes, matches after a failing attempt, uses
    //    multiple fixed groups, case-insensitive backrefs, or low limits (never hit a limit where
    //    C succeeds).
    let cases: &[(&str, u32, &[u8])] = &[
        (
            r"(.)(?:\1|\1\1)+[bc]",
            ONIG_OPTION_CAPTURE_GROUP,
            b"aaaaaab",
        ),
        (
            r"(.)(?:\1|\1\1)+[bc]",
            ONIG_OPTION_CAPTURE_GROUP,
            b"aaaaaaaaaaaabbbbbbc",
        ),
        (
            r"(.)(?:a|aa|b)+\1x",
            ONIG_OPTION_CAPTURE_GROUP,
            b"abaaaaaaaaaaaaaabx",
        ),
        (
            r"(.)(.)(?:\1|\2)+x",
            ONIG_OPTION_CAPTURE_GROUP,
            b"abaaaaaabaabbx",
        ),
        (
            r"(.)(?:\1|\1\1)+[bc]",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
            b"aAaAaAb",
        ),
        (
            r"(.)(?:\1|\1\1)+[bc]",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_IGNORECASE,
            b"aAaAaABbbbC",
        ),
        (
            r"(..)(?:.|..)+\1[xy]",
            ONIG_OPTION_CAPTURE_GROUP,
            b"abcdefghiabx",
        ),
        (
            r"(..)(?:.|..)+\1[xy]",
            ONIG_OPTION_CAPTURE_GROUP,
            b"abcdefghijx",
        ),
        (
            r"(.)(?:a|aa)+\1[xy]",
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
            b"baaaaaaaabxaaaaabx",
        ),
        // Truncated UTF-8 in fixed group must never panic or falsely reuse across attempts.
        (
            r"([^a])(?:b|bb)+\1x",
            ONIG_OPTION_CAPTURE_GROUP,
            b"\xc3bbbbbb\xc3x",
        ),
        (
            r"([^a])(?:b|bb)+\1x",
            ONIG_OPTION_CAPTURE_GROUP,
            b"bbbbb\xf0",
        ),
    ];
    for &(pat, opt, sub) in cases {
        let re = compile(pat, opt).unwrap();
        for rm in [0, 1, 2, 5, 10, 25, 50, 100, 500, 10_000] {
            agree(&re, pat, sub, rm, 0);
        }
    }

    // 4. Dirty-only `Known::start` clearing across shrinking and growing subjects on a shared
    //    `Scratch` (long miss -> short hit -> long hit -> short miss).
    let re_dirty = compile(r"(?:b+)+x|a", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_miss = format!("{}y", "b".repeat(4_000));
    let short_hit = format!("{}x", "b".repeat(40));
    let long_hit = format!("{}a", "b".repeat(4_000));
    let short_miss = format!("{}y", "b".repeat(40));
    let mut shared = Scratch::new();
    for _ in 0..3 {
        assert_eq!(
            search(&re_dirty, &mut shared, long_miss.as_bytes(), 0),
            Ok(None)
        );
        assert_eq!(
            search(&re_dirty, &mut shared, short_hit.as_bytes(), 0),
            Ok(Some(vec![Some((0, 41))]))
        );
        assert_eq!(
            search(&re_dirty, &mut shared, long_hit.as_bytes(), 0),
            Ok(Some(vec![Some((4_000, 4_001))]))
        );
        assert_eq!(
            search(&re_dirty, &mut shared, short_miss.as_bytes(), 0),
            Ok(None)
        );
    }

    // 5. Long texts (250 KB - 1 MB, > MOST_KNOWN_COST_BYTES states but <= MOST_KNOWN_BITS):
    //    `per_attempt` linear scans must still return the true mismatch instead of falling back
    //    to `-17`, while changing-group misses past `2M / span` still stay bounded via `cost_base`.
    if !cfg!(miri) {
        let mut s = Scratch::new();
        let re_xa = compile(r"(x)(?:a|aa)+\1", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut sub_xa = vec![b'a'; 300_000];
        sub_xa[0] = b'x';
        assert_eq!(search(&re_xa, &mut s, &sub_xa, 0), Ok(None));

        let re_xab = compile(r"(x)(?:ab|a|b)*\1c", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut sub_xab = Vec::with_capacity(300_002);
        sub_xab.push(b'x');
        for _ in 0..150_000 {
            sub_xab.extend_from_slice(b"ab");
        }
        sub_xab.push(b'c');
        assert_eq!(search(&re_xab, &mut s, &sub_xab, 0), Ok(None));

        let sub_1m = vec![b'a'; 1_000_000];
        assert_eq!(search(&re_a, &mut s, &sub_1m, 0), Ok(None));

        // Changing groups starting past 250 KB (outside `0..MOST_KNOWN_COST_BYTES`) must still
        // record exponential costs via `cost_base` and return `-17` quickly instead of O(N^2).
        let mut late_diff = vec![b'z'; 250_000];
        late_diff.extend_from_slice(&make_distinct(8_000));
        let got = search(&re_pair, &mut s, &late_diff, 0);
        assert_eq!(got, Err(ONIGERR_RETRY_LIMIT_IN_MATCH_OVER));
    }

    // 6. Strict lower-bound check for `Known::costs` (`decode_cost`): C returns no match (not a
    //    limit error) on both cases, so an inflated cost bound (2x or 4x) would falsely trigger
    //    `-17`/`-18`. Warm each regex first so `Mode::KNOWN` runs.
    let cost_cases: &[(&str, &[u8], u64, u64)] = &[
        // Catches 4x too-high `decode_cost`.
        (r"(?i:(a))\1?{0,3}x", b"aaaaaaaaaaaaaaaaaaaac", 50, 500),
        // Catches 2x too-high `decode_cost`.
        (r"(.)a*(?:(?:a|ab|b)\1?*?|\1)+?\z", b"aaaaaax", 3_000, 3_000),
    ];
    for &(pat, sub, rm, rs) in cost_cases {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(rm);
        light.set_retry_limit_in_search(rs);
        let mut full = Scratch::new();
        full.force_full();
        full.set_retry_limit_in_match(rm);
        full.set_retry_limit_in_search(rs);
        // Repeat enough times to warm `one_pass` and exercise `Mode::KNOWN`.
        for _ in 0..4 {
            let got = search(&re, &mut light, sub, 0);
            let want = search(&re, &mut full, sub, 0);
            assert_eq!(want, Ok(None), "expected C mismatch for {pat}");
            assert_eq!(
                got,
                Ok(None),
                "false limit error for {pat} (rm={rm}, rs={rs})"
            );
        }
    }
}

/// Slim Teddy multi-literal & `(?i)` prefilter parity with full matcher across valid, malformed,
/// overlong UTF-8, callouts, `range < str.len()`, `FIND_LONGEST`, and backward search.
#[test]
fn teddy_prefilter_agrees_with_full_matcher() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::ONIG_OPTION_NONE;

    let pad = ".".repeat(80);
    let cases: &[(&str, u32, Vec<u8>)] = &[
        // Multi-literal alternations (k = 3 and k = 2)
        (
            "foo|bar|baz|qux",
            ONIG_OPTION_CAPTURE_GROUP,
            format!("{pad}bar").into_bytes(),
        ),
        (
            "foo|bar|needle|configuration",
            ONIG_OPTION_CAPTURE_GROUP,
            format!("{pad}configuration").into_bytes(),
        ),
        (
            "fo|ba|qu",
            ONIG_OPTION_CAPTURE_GROUP,
            format!("{pad}qu").into_bytes(),
        ),
        (
            "aa0|bb1|cc2|dd3|ee4|ff5|gg6|hh7|ii8|jj9|kk0|ll1|mm2|nn3|oo4|pp5|qq6|rr7",
            ONIG_OPTION_CAPTURE_GROUP,
            format!("{pad}rr7").into_bytes(),
        ),
        // Case-insensitive pure ASCII alternations (Teddy enabled)
        (
            "QUUX|CORGE|GRAULT|GARPLY",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}gArPlY").into_bytes(),
        ),
        (
            "QUUX|CORGE|GRAULT|GARPLY",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"\xe3\x81qUuX_cOrGe"].concat(),
        ),
        (
            "foo|bar|baz",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}BaZ").into_bytes(),
        ),
        // Case-insensitive single literal (Teddy declined, parity verified)
        (
            "NEEDLE",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}nEeDlE").into_bytes(),
        ),
        // Case-insensitive mixed ASCII + non-ASCII (valid, malformed trail, 3/4-byte overlong)
        (
            "zürich|CONFIGURATION",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}ZÜRICH").into_bytes(),
        ),
        (
            "zürich|CONFIGURATION",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"z\xc3\x3crich"].concat(),
        ),
        (
            "zürich|CONFIGURATION",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"z\xe0\x83\xbcrich"].concat(),
        ),
        (
            "zürich|CONFIGURATION",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"z\xf0\x80\x83\xbcrich"].concat(),
        ),
        (
            "zürich|CONFIGURATION",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}configuration").into_bytes(),
        ),
        // Multi-char folds and long-s / Kelvin K
        (
            "strasse|straße|kilo",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}STRAẞE").into_bytes(),
        ),
        (
            "strasse|straße|kilo",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"\xc5?trasse"].concat(),
        ),
        (
            "ask|pass|paß|desk",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"a\xc5?k"].concat(),
        ),
        (
            "ask|pass|paß|desk",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"a\xe0\x85\xbfk"].concat(),
        ),
        (
            "ask|pass|paß|desk",
            ONIG_OPTION_IGNORECASE,
            [pad.as_bytes(), b"as\xe2\x84\xaa"].concat(),
        ),
        (
            "ask|pass|paß|desk",
            ONIG_OPTION_IGNORECASE,
            format!("{pad}PAẞ").into_bytes(),
        ),
        // Callout disables Teddy
        (
            "(*COUNT)foo|bar",
            ONIG_OPTION_NONE,
            format!("{pad}bar").into_bytes(),
        ),
        (
            "foo(*ERROR{-7})|bar",
            ONIG_OPTION_NONE,
            format!("{pad}bar").into_bytes(),
        ),
        (
            "(*FAIL)foo|bar",
            ONIG_OPTION_NONE,
            format!("{pad}bar").into_bytes(),
        ),
        // Malformed UTF-8 hiding `foo` inside an incomplete 3-byte sequence (both near and >64B)
        ("foo|bar", ONIG_OPTION_NONE, b"\xe3\x81foo".to_vec()),
        (
            "foo|bar",
            ONIG_OPTION_NONE,
            [pad.as_bytes(), b"\xe3\x81foo"].concat(),
        ),
        (
            "foo|bar",
            ONIG_OPTION_NONE,
            [pad.as_bytes(), b"\xe3\x81foo_bar"].concat(),
        ),
        // FIND_LONGEST
        (
            "foo|foobar|baz",
            ONIG_OPTION_FIND_LONGEST | ONIG_OPTION_CAPTURE_GROUP,
            format!("{pad}foobar").into_bytes(),
        ),
        // Multiline `^` (both short and > SHORT so `is_of_line` in `search_loop` runs)
        (
            "^foo|^bar",
            ONIG_OPTION_MULTILINE,
            format!("{pad}foo\nbar").into_bytes(),
        ),
        (
            "^foo|^bar",
            ONIG_OPTION_MULTILINE,
            format!(
                "{}xfoo\nybar\n{}xfoo\nbar",
                "a\n".repeat(140),
                "b".repeat(80)
            )
            .into_bytes(),
        ),
        (
            "^foo|^bar",
            ONIG_OPTION_MULTILINE,
            format!("{}xfoo\nybar", "a\n".repeat(140)).into_bytes(),
        ),
        // Short subjects hitting `places == 0` and `s >= limit` inside `teddy_search`
        ("foo|bar|baz", ONIG_OPTION_NONE, b"xxxx".to_vec()),
        ("foo|bar|baz", ONIG_OPTION_NONE, b"xxxxxx".to_vec()),
        // Malformed UTF-8 hiding match past `NEAR = 4` bytes inside `teddy_search`
        ("foo|bar|baz", ONIG_OPTION_NONE, b"xxxx\xe3\x81foo".to_vec()),
        (
            "foo|bar|baz",
            ONIG_OPTION_NONE,
            b"xxxx\xe3\x81foo_bar".to_vec(),
        ),
    ];

    // Also exercise Teddy under `Encoding::Ascii` (including `IGNORECASE`, POSIX classes, and word
    // boundaries).
    for (pat, opt) in [
        ("foo|bar|baz", ONIG_OPTION_NONE),
        ("foo|bar|baz", ONIG_OPTION_IGNORECASE),
        (r"\b(?:foo|bar|baz)\b", ONIG_OPTION_IGNORECASE),
        ("f[[:alpha:]]o|b[[:digit:]]r", ONIG_OPTION_IGNORECASE),
    ] {
        let re = onig_new(
            pat.as_bytes(),
            opt,
            Encoding::Ascii,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        let long_sub = format!("{}xFoO BaR", ".".repeat(300));
        let miss_sub = ".".repeat(300);
        for sub in [long_sub.as_bytes(), miss_sub.as_bytes(), b"baz"] {
            let mut mp_l = MatchParam::new();
            let mut mp_f = MatchParam::new();
            mp_f.force_full();
            let mut rl = Region::new();
            let mut rf = Region::new();
            assert_eq!(
                onig_search_with_param(
                    &re,
                    sub,
                    0,
                    sub.len(),
                    Some(&mut rl),
                    ONIG_OPTION_NONE,
                    &mut mp_l
                ),
                onig_search_with_param(
                    &re,
                    sub,
                    0,
                    sub.len(),
                    Some(&mut rf),
                    ONIG_OPTION_NONE,
                    &mut mp_f
                ),
                "ascii {pat}"
            );
            assert_eq!((&rl.beg, &rl.end), (&rf.beg, &rf.end));
        }
    }

    for (pat, opt, subject) in cases {
        let re = compile(pat, *opt).unwrap();
        agree(&re, pat, subject, 100_000, 0);
        // Also test `range < str.len()` and backward search (`start >= range`) via low-level API.
        let low = onig_new(
            pat.as_bytes(),
            *opt,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        let len = subject.len();
        for (start, range) in [
            (0, len),
            (0, len.saturating_sub(1)),
            (0, len.saturating_sub(3)),
            (0, len.saturating_sub(5)),
            (len, 0),
            (len.saturating_sub(1), 0),
            (len, len / 2),
        ] {
            let mut mp_light = MatchParam::new();
            let mut mp_full = MatchParam::new();
            mp_full.force_full();
            let mut reg_light = Region::new();
            let mut reg_full = Region::new();
            let got = onig_search_with_param(
                &low,
                subject,
                start,
                range,
                Some(&mut reg_light),
                ONIG_OPTION_NONE,
                &mut mp_light,
            );
            let want = onig_search_with_param(
                &low,
                subject,
                start,
                range,
                Some(&mut reg_full),
                ONIG_OPTION_NONE,
                &mut mp_full,
            );
            assert_eq!(got, want, "{pat} start={start} range={range}");
            if got.as_ref().is_ok_and(Option::is_some) {
                assert_eq!(
                    (&reg_light.beg, &reg_light.end),
                    (&reg_full.beg, &reg_full.end),
                    "{pat} spans start={start} range={range}"
                );
            }
        }
    }
}

/// Repeats of what has no bytes, in each other, must not take 3 times as long to compile for each
/// level: 30 levels would never end.
#[test]
fn nested_empty_repeats_compile_fast() {
    for (open, close) in [("(", "){3}"), ("(?:", "(?=a)){3}"), ("(?>", "\\b){3}")] {
        for levels in 1..=30 {
            let nested = format!("{}(){}", open.repeat(levels), close.repeat(levels));
            let pattern = format!("foo|{nested}bar");
            let start = std::time::Instant::now();
            let result = Regex::new(pattern.as_bytes(), 0);
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "{pattern} took {:?}",
                start.elapsed()
            );
            assert!(result.is_ok(), "{pattern}");
        }
    }
}

/// Texts where the scan for `.*x` stops at what is not well-formed and goes on behind it, and `\W` of
/// ASCII over other characters, of which some are longer than they have to be.
#[test]
fn scans_that_go_on_after_malformed_text() {
    const WORD_IS_ASCII: u32 = 1 << 16;
    let capture = ONIG_OPTION_CAPTURE_GROUP;
    let all = capture | ONIG_OPTION_MULTILINE;
    let patterns: [(&str, &[u8], u32); 11] = [
        ("x", b".*x", capture),
        ("x1", b".*x1", capture),
        ("x1 of all", b".*x1", all),
        ("lead", ".*é1".as_bytes(), all),
        ("class", b"[^z]*x1", capture),
        ("no word", b"\\W+x", capture | WORD_IS_ASCII),
        ("no word, é", "(\\W+)é1".as_bytes(), capture | WORD_IS_ASCII),
        ("two", b"\\W{2,}-1", capture | WORD_IS_ASCII),
        // which can go back into the run
        (
            "class after",
            "\\W+[é-]1".as_bytes(),
            capture | WORD_IS_ASCII,
        ),
        ("group", "(\\W+)[é-]".as_bytes(), capture | WORD_IS_ASCII),
        (
            "ways after",
            "\\W+(?:é|-)1".as_bytes(),
            capture | WORD_IS_ASCII,
        ),
    ];
    let bad: [&[u8]; 9] = [
        b"\xff",
        b"\x80",
        b"\xc3",
        b"\xe3\x81",
        b"\xf0\x9f",
        b"\xc3x",
        b"\xe3xx",
        // `A`, longer than it has to be
        b"\xc1\x81",
        b"\xf5\x80",
    ];
    let ends: [&[u8]; 6] = [
        b"x1",
        b"x x x",
        "é1 é".as_bytes(),
        b"\x80-\x80-\x801",
        // `\x80` as the second byte of a character as well
        b"\x801\xc2\x80\xc2\x80-",
        "-1éé-\n".as_bytes(),
    ];
    let n = if cfg!(miri) { 1 } else { 4 };
    for (name, pattern, options) in patterns {
        let re = Regex::new(pattern, options).unwrap();
        let mut warm = Scratch::new();
        for _ in 0..3 {
            let _ = re.search_in(&mut warm, &[b'z'; 300], 0);
        }
        for bad in bad {
            for end in ends {
                for (fill, len) in [("-", 20), ("-", 70), ("- xé", 40), ("é", 50)] {
                    for before in [0, 1, 15, 40].into_iter().take(n) {
                        let text = [
                            fill.repeat(before).as_bytes(),
                            bad,
                            fill.repeat(len).as_bytes(),
                            bad,
                            bad,
                            fill.repeat(len / 2).as_bytes(),
                            end,
                        ]
                        .concat();
                        agree(&re, name, &text, 10_000, 0);
                    }
                }
            }
        }
    }
}

/// What C finds, as the matchers share how they go over such a loop: `A` that is longer than it has to
/// be is a word character (also in tools/cases/after_malformed.txt).
#[test]
fn no_word_character_of_ascii_in_two_bytes() {
    let re = Regex::new(b"\\W+x", ONIG_OPTION_CAPTURE_GROUP | 1 << 16).unwrap();
    for n in [1, 20, 200] {
        let run = "é".repeat(n);
        for (between, at) in [(&b""[..], Some((0, 2 * n + 1))), (b"\xc1\x81", None)] {
            let text = [run.as_bytes(), between, b"x"].concat();
            let mut scratch = Scratch::new();
            for _ in 0..4 {
                let found = search(&re, &mut scratch, &text, 0);
                assert_eq!(
                    found,
                    Ok(at.map(|span| vec![Some(span)])),
                    "{n} {between:?}"
                );
            }
        }
    }
}

/// Regression tests for review findings on Slim Teddy, ADR-0006 `one_pass` handoff, `Mode::KNOWN`
/// limits (`per_attempt` search retry limit and match-stack limit), and `(?i)[\x{1c4}]` folding.
#[test]
fn review_findings_teddy_limits_and_handoff() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::{
        ONIGERR_MATCH_STACK_LIMIT_OVER, ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER, ONIG_OPTION_NONE,
    };

    // 1. Positive lookbehind in UTF-8 can advance `s` past `start` on malformed UTF-8:
    //    `(?<=\w)ab|é` on `[0xc3, 0xc3, b'a', b'b', b'x', 0xc3, 0x9f]` from start=1 matches 1..4.
    {
        let pat = r"(?<=\w)ab|é";
        let sub: &[u8] = &[0xc3, 0xc3, 0x61, 0x62, 0x78, 0xc3, 0x9f];
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(100_000);
        let mut full = Scratch::new();
        full.force_full();
        full.set_retry_limit_in_match(100_000);
        let got = search(&re, &mut light, sub, 1);
        let want = search(&re, &mut full, sub, 1);
        assert_eq!(
            got.as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .and_then(|v| v[0]),
            Some((1, 4))
        );
        assert_eq!(got, want);
        agree(&re, pat, sub, 100_000, 0);
    }

    // 2. Teddy nibble cross-product false positives (`' '` = 0x20 from `'@'`=0x40 & `'#'`=0x23)
    //    must be filtered by `reg.map_set` so Teddy never tries positions C's `map_search` skips.
    {
        let pat = r"(?=(?:\s|\s\s)*!)(?:[@#][@#]|aa)";
        let spaces = [b' '; 40];
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        for start in 0..=spaces.len() {
            let mut light = Scratch::new();
            light.set_retry_limit_in_match(10_000_000);
            assert_eq!(
                search(&re, &mut light, &spaces, start),
                Ok(None),
                "start={start}"
            );
        }
        // Also verify `teddy_search` still finds true matches after many false-positive spaces.
        let mut with_hit = vec![b' '; 80];
        with_hit.extend_from_slice(b"!@#");
        let pat_hit = r"(?=(?:\s|\s\s)*!)(?:[@#][@#]|aa)";
        let re_hit = compile(pat_hit, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        agree(&re_hit, pat_hit, &with_hit, 100_000, 0);
        let pat_plain = r"[@#][@#]|aa";
        let re_plain = compile(pat_plain, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut plain_hit = vec![b' '; 100];
        plain_hit.extend_from_slice(b"@#");
        agree(&re_plain, pat_plain, &plain_hit, 100_000, 0);
    }

    // 3. Partial `one_pass` handoff (`left_at > 0`) must not fail with `-15` where C's `alloca`
    //    stack doubled 160 -> 320 on an earlier attempt and returned mismatch (`-1`).
    {
        let prev = onig_new(
            b"a+[bc]",
            ONIG_OPTION_CAPTURE_GROUP,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        let re = onig_new(
            br"(?:(?:(a)|b){1,40}\z,)+",
            ONIG_OPTION_CAPTURE_GROUP,
            Encoding::Utf8,
            &ONIG_SYNTAX_PERL_NG,
            0,
        )
        .unwrap();
        let sub = format!(
            "{}acac{}ac{}cb",
            "a".repeat(48),
            "a".repeat(48),
            "a".repeat(58)
        );
        // Warm up `re` just like `search_dump` does.
        let mut warm = MatchParam::new();
        warm.retry_limit_in_match = 160;
        warm.match_stack_limit = 50;
        for _ in 0..2 {
            let _ = onig_search_with_param(
                &re,
                sub.as_bytes(),
                0,
                sub.len(),
                None,
                ONIG_OPTION_NONE,
                &mut warm,
            );
        }
        let mut mp = MatchParam::new();
        mp.retry_limit_in_match = 120;
        mp.match_stack_limit = 1000;
        let _ = onig_search_with_param(&prev, b"aaab", 0, 4, None, ONIG_OPTION_NONE, &mut mp);
        mp.retry_limit_in_match = 160;
        mp.match_stack_limit = 50;
        let mut region = Region::new();
        assert_eq!(
            onig_search_with_param(
                &re,
                sub.as_bytes(),
                0,
                sub.len(),
                Some(&mut region),
                ONIG_OPTION_NONE,
                &mut mp,
            ),
            Ok(None)
        );
        assert_eq!(
            onig_search_with_param(
                &re,
                sub.as_bytes(),
                0,
                sub.len(),
                None,
                ONIG_OPTION_NONE,
                &mut mp,
            ),
            Ok(None)
        );
    }

    // 4. `Mode::KNOWN` with `per_attempt == true` must account backtracks toward
    //    `retry_limit_in_search`, returning `-18` quickly instead of O(N^2).
    {
        let re = compile(r"(.)(?:a|a)*\1[yz]", ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let sub = format!("{}by", "a".repeat(8_000));
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(10_000_000);
        light.set_retry_limit_in_search(100_000);
        assert_eq!(
            search(&re, &mut light, sub.as_bytes(), 0),
            Err(ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER)
        );
    }

    // 5. `Mode::KNOWN` must enforce `match_stack_limit` exactly (counting non-`FAILED` entries,
    //    not amortized by `len / 2`), so large inputs stay bounded and `n_failed` tracks unwinds.
    {
        let re = compile(
            r"(?:(?:b|b)*q|b*(?:a|a)*[cd])[xz]",
            ONIG_OPTION_CAPTURE_GROUP,
        )
        .unwrap();
        let sub = format!("{}{}cy", "b".repeat(8), "a".repeat(50_000));
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(10_000_000);
        light.set_match_stack_limit(1_000);
        assert_eq!(
            search(&re, &mut light, sub.as_bytes(), 0),
            Err(ONIGERR_MATCH_STACK_LIMIT_OVER)
        );

        // Just past the limit (400): previously an amortized `len/2` check could skip past cap
        // when `FAILED` marks inflated `back.len()`, letting the attempt finish without `-15`.
        let sub_over = format!("{}{}cy", "b".repeat(8), "a".repeat(250));
        let mut over = Scratch::new();
        over.set_retry_limit_in_match(10_000_000);
        over.set_match_stack_limit(400);
        assert_eq!(
            search(&re, &mut over, sub_over.as_bytes(), 0),
            Err(ONIGERR_MATCH_STACK_LIMIT_OVER)
        );

        // Below the limit after unwinding branch 1's `FAILED` marks: must still return mismatch
        // (verifying `n_failed` is decremented accurately on unwind without drifting).
        let sub_under = format!("{}{}cy", "b".repeat(8), "a".repeat(120));
        let mut under = Scratch::new();
        under.set_retry_limit_in_match(10_000_000);
        under.set_match_stack_limit(400);
        assert_eq!(search(&re, &mut under, sub_under.as_bytes(), 0), Ok(None));
    }
}

/// Lazy bounded loops inside atomic groups or condition tests must not be promoted past
/// `CutToMark` into greedy `Mode::NONE`/`Mode::SOME`, and `fused_lookbehind` must reject
/// `s > end` after a truncated UTF-8 character.
#[test]
fn lazy_loop_cut_to_mark_and_fused_lookbehind_past_end() {
    for (pat, sub, want) in [
        (r"^(?>a{1,5}?)b", b"aab".as_slice(), None),
        (r"(?>a{1,5}?)b", b"aab".as_slice(), Some((1, 3))),
        (r"^(?>a{0,5}?)b", b"ab".as_slice(), None),
        (r"^(?>a{1,5}?b?)c", b"aac".as_slice(), None),
        (r"^(?(a{1,5}?)b|c)", b"aab".as_slice(), None),
        (r"[^x](?<=\x00)", b"\xe0".as_slice(), None),
        (r"[^x](?<=\x00)", b"\xc3".as_slice(), None),
    ] {
        let re = compile(pat, ONIG_OPTION_CAPTURE_GROUP).unwrap();
        let mut light = Scratch::new();
        let mut full = Scratch::new();
        full.force_full();
        // Run enough searches to ensure `one_pass` is warmed up and exercised.
        for _ in 0..4 {
            let got = search(&re, &mut light, sub, 0);
            let exp = search(&re, &mut full, sub, 0);
            assert_eq!(got, exp, "light vs full for {pat} on {sub:?}");
            let got_span = got.unwrap().map(|_| light.span(0).unwrap());
            assert_eq!(got_span, want, "expected span for {pat} on {sub:?}");
        }
    }
}

/// `Literal::CharAtEnd` and `Literal::CharAtLastLine` fast paths must agree with `force_full()`
/// across ASCII, trailing newlines, UTF-8, malformed UTF-8 near the end, subranges, backward
/// searches, and option flags.
#[test]
fn char_at_end_fast_path_agrees_with_full_matcher() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::{
        ONIG_OPTION_FIND_NOT_EMPTY, ONIG_OPTION_MATCH_WHOLE_STRING, ONIG_OPTION_NONE,
        ONIG_OPTION_NOTEOL, ONIG_OPTION_NOT_END_STRING,
    };

    let patterns = [
        r"\w\Z",
        r"\w\z",
        r"\s\Z",
        r"\s\z",
        r"[a-z]\Z",
        r"(?i)a\Z",
        r".\Z",
        r"(?m).\Z",
        r"\W\Z",
        r"[あ-お]\Z",
        r"[^a]\Z",
        r"[^a]\z",
    ];
    let subjects: &[&[u8]] = &[
        b"",
        b"a",
        b"\n",
        b" ",
        b"a\n",
        b" \n",
        b"ab",
        b"ab\n",
        b"a\n\n",
        b"firstName",
        b"firstName\n",
        "café".as_bytes(),
        "café\n".as_bytes(),
        "日本語".as_bytes(),
        "日本語\n".as_bytes(),
        "éa".as_bytes(),
        "éa\n".as_bytes(),
        b"\xc3a",
        b"\xc3a\n",
        b"\xf0abc",
        b"\xf0abcd",
        b"\xf0\x80\x80a",
        b"\xf0\x80\x80abcd",
        b"\xf0abc\n",
        b"\xc3\n",
        b"a\n\x80",
        b"\x80a",
        b"\x80\n",
    ];
    let opts = [
        ONIG_OPTION_NONE,
        ONIG_OPTION_CAPTURE_GROUP,
        ONIG_OPTION_FIND_LONGEST,
        ONIG_OPTION_FIND_NOT_EMPTY,
        ONIG_OPTION_MATCH_WHOLE_STRING,
        ONIG_OPTION_NOT_END_STRING,
        ONIG_OPTION_NOTEOL,
    ];
    for &pat in &patterns {
        for &opt in &opts {
            let re = onig_new(
                pat.as_bytes(),
                opt,
                Encoding::Utf8,
                &ONIG_SYNTAX_PERL_NG,
                4096,
            )
            .unwrap();
            let mut mp_fast = MatchParam::new();
            let mut mp_full = MatchParam::new();
            mp_full.force_full();
            let mut reg_fast = Region::new();
            let mut reg_full = Region::new();
            for &sub in subjects {
                for start in 0..=sub.len() {
                    let r_fast = onig_search_with_param(
                        &re,
                        sub,
                        start,
                        sub.len(),
                        Some(&mut reg_fast),
                        0,
                        &mut mp_fast,
                    );
                    let r_full = onig_search_with_param(
                        &re,
                        sub,
                        start,
                        sub.len(),
                        Some(&mut reg_full),
                        0,
                        &mut mp_full,
                    );
                    assert_eq!(
                        r_fast, r_full,
                        "pat={pat} opt={opt} sub={sub:?} start={start}"
                    );
                    if r_fast.is_ok_and(|x| x.is_some()) {
                        assert_eq!(
                            (&reg_fast.beg, &reg_fast.end),
                            (&reg_full.beg, &reg_full.end),
                            "region pat={pat} opt={opt} sub={sub:?} start={start}"
                        );
                    }
                }
                // Subrange and backward searches.
                if sub.len() >= 2 {
                    let mid = sub.len() - 1;
                    for (start, range) in [(0, mid), (sub.len(), 0), (mid, 0)] {
                        let r_fast = onig_search_with_param(
                            &re,
                            sub,
                            start,
                            range,
                            Some(&mut reg_fast),
                            0,
                            &mut mp_fast,
                        );
                        let r_full = onig_search_with_param(
                            &re,
                            sub,
                            start,
                            range,
                            Some(&mut reg_full),
                            0,
                            &mut mp_full,
                        );
                        assert_eq!(
                            r_fast, r_full,
                            "range pat={pat} opt={opt} sub={sub:?} {start}..{range}"
                        );
                    }
                }
            }
        }
    }
}

/// Tests `PushSet` with `other`-byte skipping on unmemoizable backref loops, `PushStr1`/`PushTable`
/// `Mode::NONE` promotion, `AnyCharStarPeekNext` direct-`last` jumps, and early `threshold_len`.
#[test]
fn vsc_case_optimizations_agree_with_full_matcher_and_limits() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;

    let re_opt = onig_new(
        b"a?b?c?",
        ONIG_OPTION_CAPTURE_GROUP,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        4096,
    )
    .unwrap();
    assert_eq!(re_opt.how(), "NONE");

    let re_alt = onig_new(
        b"a|b|c",
        ONIG_OPTION_CAPTURE_GROUP,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        4096,
    )
    .unwrap();
    assert_eq!(re_alt.how(), "NONE");

    let cases: &[(&str, &[&[u8]])] = &[
        (
            r"(a+|b)(\1|c)*d",
            &[
                b"aaad",
                b"aaacd",
                b"aaccd",
                b"bcd",
                b"bd",
                b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa aab aab",
                b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa c",
            ],
        ),
        (
            r"(a*)(\1|c)*d",
            &[b"d", b"cd", b"ad", b"aacd", b"aaaaaac", b"aaaaaa"],
        ),
        (
            r"(a+?)(\1|c)*d",
            &[b"aaad", b"aaacd", b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
        ),
        (r"a?b?c?", &[b"", b"a", b"ab", b"abc", b"bc", b"c", b"xyz"]),
        (r"a|b|c", &[b"", b"a", b"b", b"c", b"x"]),
        (r"(?:a|b|c)d", &[b"ad", b"bd", b"cd", b"ax", b"d"]),
        (r"(?>a|b|c)d", &[b"ad", b"bd", b"cd", b"ax"]),
        (
            r"^(.*)/",
            &[
                b"",
                b"no_slash",
                b"/only",
                b"a/b",
                b"test/usr/index.txt",
                b"a/b/c\nd/e/f",
                b"a/b\n",
                "日本語/ファイル/名前".as_bytes(),
                b"\xf0/a/\x80/b",
            ],
        ),
        (
            r"^(.*)/x",
            &[b"a/x", b"a/y/x", b"a/x/y", b"a/y\nb/x", b"no_slash"],
        ),
        (
            r"(?:a{2,5}b){3}",
            &[b"", b"aa", b"aaaaaaaaaaaaaaaaaac", b"aabaabaab"],
        ),
        (r"\b\w+\b(?!,)", &[b"it english about", b"a, b, c", b"a,b"]),
    ];

    for &(pat, subs) in cases {
        for opt in [
            ONIG_OPTION_CAPTURE_GROUP,
            ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ] {
            let re = compile(pat, opt).unwrap();
            let mut light = Scratch::new();
            let mut full = Scratch::new();
            full.force_full();
            for &sub in subs {
                for _ in 0..4 {
                    let got = search(&re, &mut light, sub, 0);
                    let want = search(&re, &mut full, sub, 0);
                    assert_eq!(got, want, "pat={pat} opt={opt} sub={sub:?}");
                    if got.is_ok_and(|x| x.is_some()) {
                        for g in 0..=re.captures_len() {
                            assert_eq!(
                                light.span(g),
                                full.span(g),
                                "group {g} pat={pat} opt={opt} sub={sub:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    // Low retry limits on `(a+|b)(\1|c)*d` must never hit a limit where full matcher succeeds,
    // and must still stop promptly under a low retry limit on a long non-matching subject.
    let re = compile(r"(a+|b)(\1|c)*d", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_miss = b"a".repeat(200);
    for lim in [10u64, 50, 200, 1000] {
        let mut light = Scratch::new();
        light.set_retry_limit_in_match(lim);
        let mut full = Scratch::new();
        full.force_full();
        full.set_retry_limit_in_match(lim);
        // Warm up one_pass first.
        for _ in 0..3 {
            let _ = search(&re, &mut light, b"bd", 0);
        }
        let got = search(&re, &mut light, &long_miss, 0);
        let want = search(&re, &mut full, &long_miss, 0);
        if want.is_ok() {
            assert_eq!(got, want, "lim={lim}");
        } else {
            assert_eq!(
                got,
                Err(ONIGERR_RETRY_LIMIT_IN_MATCH_OVER),
                "expected retry limit on long miss for lim={lim}"
            );
        }
    }
}

/// Bare buffer anchor fast paths (`Literal::BeginBuf`, `EndBuf`, `SemiEndBuf`), `CharAtEnd`
/// 6-byte malformed UTF-8 boundary, and `is_at_begin` with `finds_start()` on a fresh `Scratch`.
#[test]
fn bare_anchor_literals_and_anchored_finds_start() {
    use oniguruma_rs::compile::onig_new;
    use oniguruma_rs::enc::Encoding;
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
    use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
    use oniguruma_rs::types::{
        ONIG_OPTION_FIND_NOT_EMPTY, ONIG_OPTION_MATCH_WHOLE_STRING, ONIG_OPTION_NONE,
        ONIG_OPTION_NOTBOL, ONIG_OPTION_NOTEOL, ONIG_OPTION_NOT_BEGIN_STRING,
        ONIG_OPTION_NOT_END_STRING,
    };

    let subs: &[&[u8]] = &[
        b"",
        b"a",
        b"\n",
        b"a\n",
        b"abc\n",
        b"abc",
        b"\n\x80",
        b"a\n\x80",
        b"a\xc3",
        b"\xfcabcde",
        b"\xfcabcde\n",
        b"\xf8abcd",
        b"x\xfcabcde",
        b"id",
        b"in",
        b"name",
        b"nope",
        b"foo bar",
        b"bar",
    ];
    let patterns = [
        r"^",
        r"$",
        r"\A",
        r"\z",
        r"\Z",
        r".\z",
        r".\Z",
        r"\w\z",
        r"\w\Z",
        r"^(id|name|url|tags)$",
        r"\G\w",
        r"^foo",
        r"\A[ab]",
    ];
    let c_opts = [
        ONIG_OPTION_CAPTURE_GROUP,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_NOT_EMPTY,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_MATCH_WHOLE_STRING,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_FIND_LONGEST,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_NOTBOL,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_NOTEOL,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_NOT_BEGIN_STRING,
        ONIG_OPTION_CAPTURE_GROUP | ONIG_OPTION_NOT_END_STRING,
    ];
    let s_opts = [
        ONIG_OPTION_NONE,
        ONIG_OPTION_NOTBOL,
        ONIG_OPTION_NOTEOL,
        ONIG_OPTION_NOT_BEGIN_STRING,
        ONIG_OPTION_NOT_END_STRING,
    ];

    for enc in [Encoding::Utf8, Encoding::Ascii] {
        for pat in patterns {
            for copt in c_opts {
                let re = onig_new(pat.as_bytes(), copt, enc, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
                for &sub in subs {
                    let starts = [0, 1.min(sub.len()), sub.len()];
                    let ranges = [0, sub.len().saturating_sub(1), sub.len()];
                    for sopt in s_opts {
                        for &start in &starts {
                            for &range in &ranges {
                                // Fresh MatchParam every time so `!has_kept()` is exercised.
                                let mut mp_light = MatchParam::new();
                                let mut mp_full = MatchParam::new();
                                mp_full.force_full();
                                let mut reg_l = Region::new();
                                let mut reg_f = Region::new();
                                let got = onig_search_with_param(
                                    &re,
                                    sub,
                                    start,
                                    range,
                                    Some(&mut reg_l),
                                    sopt,
                                    &mut mp_light,
                                );
                                let want = onig_search_with_param(
                                    &re,
                                    sub,
                                    start,
                                    range,
                                    Some(&mut reg_f),
                                    sopt,
                                    &mut mp_full,
                                );
                                assert_eq!(
                                    got, want,
                                    "enc={enc:?} pat={pat} copt={copt} sopt={sopt} start={start} range={range} sub={sub:?}"
                                );
                                if got.is_ok_and(|x| x.is_some()) {
                                    assert_eq!(reg_l.beg, reg_f.beg);
                                    assert_eq!(reg_l.end, reg_f.end);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `skipped_alts` must never fire a limit error on a matching or atomic-cut path where C succeeds,
/// while still bounding full-failure attempts and search retries.
#[test]
fn skipped_alts_respects_cuts_and_matches_under_low_limits() {
    // Atomic group cuts 200 ALTs before failing on `c` -> C returns mismatch (0 retries), not -17.
    let atomic = compile(r"(?>(?:a|b)*)c", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let long_a = b"a".repeat(200);
    let mut sc = Scratch::new();
    sc.set_retry_limit_in_match(50);
    for _ in 0..4 {
        assert_eq!(search(&atomic, &mut sc, &long_a, 0), Ok(None));
    }

    // Partially unwound match: `(?:a|b)*` skips 200 ALTs, `d` fails (1 retry), `e` matches ->
    // C uses 1 retry and succeeds, so port must succeed with limit 50.
    let partial = compile(r"(?:a|b)*c(?:d|e)", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    let mut sub = b"a".repeat(200);
    sub.extend_from_slice(b"ce");
    let mut sc2 = Scratch::new();
    sc2.set_retry_limit_in_match(50);
    for _ in 0..4 {
        assert_eq!(
            search(&partial, &mut sc2, &sub, 0),
            Ok(Some(vec![Some((0, sub.len()))]))
        );
    }

    // Called group with counted loop and recursive MemEndRec + Return.
    let rec = compile(r"(?<x>(?:a|b){2}\g<x>?)\g<x>*", ONIG_OPTION_CAPTURE_GROUP).unwrap();
    for s in [&b"aa"[..], b"ababab", b"aabbaabx", b"x"] {
        agree(&rec, "rec_mem_end_rec", s, 10_000, 0);
    }
}

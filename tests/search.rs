//! The public API: what a caller of the C library's `onig_new` and `onig_search_with_param`
//! relies on.

use oniguruma_rs::types::*;
use oniguruma_rs::{Regex, Scratch, Span};

fn compile(p: &str) -> Regex {
    Regex::new(p.as_bytes(), ONIG_OPTION_CAPTURE_GROUP).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn spans(scratch: &Scratch) -> Vec<Span> {
    (0..scratch.len()).map(|i| scratch.span(i)).collect()
}

#[test]
fn a_search_reports_byte_spans_and_groups_that_took_no_part() {
    let re = compile("a(b)?(c)");
    assert_eq!(re.captures_len(), 2);
    assert_eq!(
        re.search(b"xac", 0).unwrap(),
        Some(vec![Some((1, 3)), None, Some((2, 3))])
    );
    assert_eq!(re.search(b"xabc", 2).unwrap(), None);
    assert_eq!(re.search(b"xabc", 9).unwrap(), None);
    // a start inside a character
    assert_eq!(
        compile("").search("é".as_bytes(), 1).unwrap(),
        Some(vec![Some((1, 1))])
    );
}

#[test]
fn group_names_map_to_their_numbers() {
    let re = compile("(?<x>a)|(?<y>b)(?<x>c)");
    let mut names: Vec<_> = re.names().collect();
    names.sort();
    assert_eq!(names, [(&b"x"[..], &[1, 3][..]), (&b"y"[..], &[2][..])]);
    let mut scratch = Scratch::new();
    assert!(re.search_in(&mut scratch, b"a", 0).unwrap());
    assert_eq!(re.name_to_backref_number(b"x", Some(&scratch)).unwrap(), 1);
    assert_eq!(re.name_to_backref_number(b"x", None).unwrap(), 3);
    assert_eq!(
        re.name_to_backref_number(b"z", None).unwrap_err().code,
        -217
    );
}

#[test]
fn errors_carry_the_code_and_oniguruma_s_words() {
    let e = Regex::new(b"(", 0).unwrap_err();
    assert_eq!(e.to_string(), "end pattern with unmatched parenthesis");
    assert_eq!(e.message(), b"end pattern with unmatched parenthesis");
    let e = Regex::new(br"\k<nope>", 0).unwrap_err();
    assert_eq!(e.message(), b"undefined name <nope> reference");
    assert_eq!(e.to_string(), "undefined name <nope> reference");
    assert!(format!("{e:?}").contains("undefined name <nope> reference"));

    // Long names are cut at 27 bytes, which may split a UTF-8 character.
    let mut pat = br"\p{".to_vec();
    pat.extend_from_slice(&[b'a'; 26]);
    pat.extend_from_slice("\u{e9}z}".as_bytes());
    let e = Regex::new(&pat, 0).unwrap_err();
    let mut want = b"invalid character property name {".to_vec();
    want.extend_from_slice(&[b'a'; 26]);
    want.extend_from_slice(b"\xc3...}");
    assert_eq!(e.message(), want);
    assert_eq!(
        e.to_string(),
        format!(
            "invalid character property name {{{}\u{fffd}...}}",
            "a".repeat(26)
        )
    );

    // Two names truncated to the same 27 bytes produce equal errors.
    let mut pat2 = br"\p{".to_vec();
    pat2.extend_from_slice(&[b'a'; 26]);
    pat2.extend_from_slice("\u{e9}different}".as_bytes());
    assert_eq!(e, Regex::new(&pat2, 0).unwrap_err());

    let nested = format!("{}a{}", "(".repeat(2000), ")".repeat(2000));
    let e = Regex::with_parse_depth_limit(nested.as_bytes(), 0, 1024).unwrap_err();
    assert_eq!(e.to_string(), "parse depth limit over");
}

/// The encoder of UTF-8 makes four bytes of a code up to `0x1fffff`, but no character starts with
/// `0xf5` or more: the string that the parser makes of such a code is refused only when the strings
/// of the pattern are looked at. The answers are the C library's.
#[test]
fn a_code_point_that_is_no_character_is_refused() {
    for code in [0x14_0000, 0x14_001a, 0x17_ffff, 0x1f_ffff] {
        for (before, after) in [("", ""), ("(", ")"), (".", ""), ("a|", ""), ("", "*")] {
            let p = format!("{before}\\x{{{code:x}}}{after}");
            let e = Regex::new(p.as_bytes(), 0).map(drop).unwrap_err();
            assert_eq!(e.code, -400, "{p}");
        }
        let class = format!("[\\x{{{code:x}}}]");
        assert!(Regex::new(class.as_bytes(), 0).is_ok(), "{class}");
    }
    for p in [r"\x{13ffff}", r"\x{10ffff}", r"\x{d800}"] {
        assert!(Regex::new(p.as_bytes(), 0).is_ok(), "{p}");
    }
}

#[test]
fn limits_stop_a_search() {
    // Memoizable exponential patterns finish linearly instead of hitting retry limits (ADR-0006),
    // both on the first (cold) search and on warmed searches.
    let memo = compile(r"(a+)+b");
    let subject = [b'a'; 40];
    let mut scratch = Scratch::new();
    assert!(!memo.search_in(&mut scratch, &subject, 0).unwrap());
    assert!(!memo.search_in(&mut scratch, &subject, 0).unwrap());

    // Unmemoizable patterns still respect retry-limit-in-match and retry-limit-in-search.
    let re = compile(r"(?:(a)|a)*\1b");
    let subject = [&[b'a'; 30][..], b"-b"].concat();
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(1000);
    let e = re.search_in(&mut scratch, &subject, 0).unwrap_err();
    assert_eq!(
        (e.code, e.to_string()),
        (-17, "retry-limit-in-match over".into())
    );
    scratch.set_retry_limit_in_match(u64::MAX);
    scratch.set_retry_limit_in_search(1000);
    assert_eq!(
        re.search_in(&mut scratch, &subject, 0).unwrap_err().code,
        -18
    );

    // Deep per-character stack usage still respects match-stack-limit.
    let re = compile("(a|ab)*c");
    let mut scratch = Scratch::new();
    scratch.set_match_stack_limit(100);
    let subject = [&[b'a'; 1000][..], b"c"].concat();
    let e = re.search_in(&mut scratch, &subject, 0).unwrap_err();
    assert_eq!(
        (e.code, e.to_string()),
        (-15, "match-stack limit over".into())
    );
}

/// Suffix memoization handles backtracking tails past atomic groups, lookarounds, `\K`, and
/// straight-line prefix backreferences in linear time while preserving exact matches and captures.
#[test]
fn suffix_memoization_finishes_linearly_and_preserves_captures() {
    let long = "a".repeat(40);
    for pattern in [
        r"(?>a?)(a+)+c",
        r"(?=a)(a+)+c",
        r"a\K(a+)+c",
        r"(a)(a+)+\1c",
        r"(.)(a+)+\1c",
    ] {
        let re = compile(pattern);
        let mut scratch = Scratch::new();
        for _ in 0..3 {
            assert!(
                !re.search_in(&mut scratch, long.as_bytes(), 0)
                    .unwrap_or_else(|e| panic!("{pattern}: {e}")),
                "{pattern}"
            );
        }
    }
    // With a match present, captures and `\K` match C's exact spans.
    let re = compile(r"(.)(a+)+\1c");
    let mut scratch = Scratch::new();
    assert!(re.search_in(&mut scratch, b"baaaabc", 0).unwrap());
    assert_eq!(
        spans(&scratch),
        vec![Some((0, 7)), Some((0, 1)), Some((1, 5))]
    );
    // Straight-line prefix backref cleared per attempt: failed attempt at 'b' must not poison
    // matching attempt at 'a'.
    assert!(re.search_in(&mut scratch, b"baaaaaaac", 0).unwrap());
    assert_eq!(
        spans(&scratch),
        vec![Some((1, 9)), Some((1, 2)), Some((2, 7))]
    );
    let re = compile(r"a\K(a+)+c");
    assert!(re.search_in(&mut scratch, b"aaaaac", 0).unwrap());
    assert_eq!(spans(&scratch), vec![Some((1, 6)), Some((1, 5))]);
}

/// The matcher's stack is on the heap: no subject overflows the native one.
#[test]
fn a_long_backtracking_match_fits_a_small_thread() {
    // A quarter of a byte for each of the subject. Unoptimized code on Windows needs more than 64 KiB
    // for the calls alone.
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| {
            let subject = vec![b'a'; 1 << 20];
            let mut scratch = Scratch::new();
            for p in [
                "(?:a|b)*",
                "(a)*",
                "(?:(a)|b)*?$",
                "(?<n>a\\g<n>?)",
                "(?>a*)*+",
            ] {
                compile(p).search_in(&mut scratch, &subject, 0).unwrap();
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A reused `Scratch` must answer every search as a fresh one does, also when it serves patterns
/// whose stacks are laid out for different numbers of groups.
#[test]
fn a_reused_scratch_answers_as_a_fresh_search_does() {
    let patterns = [
        "(a|b)*c",
        "((((((a))))))+",
        "x",
        r"(?<n>\w+)\s+\k<n>",
        "(?:a*)*b",
        "",
        "(?=(a))a",
        "((((((((((((((((((((((((((((a))))))))))))))))))))))))))))",
    ];
    let subjects = ["", "abc", &"a".repeat(500), "hello hello", "bbbb", "zzz"];
    let compiled: Vec<Regex> = patterns.iter().map(|p| compile(p)).collect();
    let mut shared = Scratch::new();
    for _ in 0..3 {
        for re in &compiled {
            for subject in subjects {
                let bytes = subject.as_bytes();
                for start in 0..=bytes.len().min(20) {
                    let fresh = re.search(bytes, start).unwrap();
                    let found = re.search_in(&mut shared, bytes, start).unwrap();
                    assert_eq!(found.then(|| spans(&shared)), fresh);
                    assert_eq!(
                        re.matches_in(&mut shared, bytes, start).unwrap(),
                        fresh.is_some()
                    );
                }
            }
        }
    }
}

#[test]
fn one_regex_serves_several_threads() {
    let re = compile(r"(?<n>a+)b(*COUNT[t])");
    std::thread::scope(|scope| {
        for i in 1..8 {
            let re = &re;
            scope.spawn(move || {
                let subject = format!("{}b", "a".repeat(i));
                let mut scratch = Scratch::new();
                for _ in 0..200 {
                    assert!(re.search_in(&mut scratch, subject.as_bytes(), 0).unwrap());
                    assert_eq!(scratch.span(0), Some((0, i + 1)));
                }
            });
        }
    });
}

/// Patterns for which a search looks for more than the compiler has: how the light matcher can make
/// an attempt, and later what one has to start with.
const LOOKED_INTO: [&str; 9] = [
    "[ab]0",
    "(a|0)$",
    "^\\w+x",
    "\\d+\\w",
    "q.*?k",
    "(a+)+b",
    "[é0]a|あ",
    "(?<!a)b+",
    "\\Ab?c",
];

/// Short texts and long ones, with a match where the search starts, further on, and none.
fn texts() -> [String; 6] {
    [
        "a0 qk aab éa".into(),
        ". . 0a bc\n0 xx\nabx".into(),
        String::new(),
        format!("{}a0b", "- ".repeat(200)),
        format!("{}\nab1x qék あ", "é.".repeat(150)),
        "~".repeat(300),
    ]
}

/// What a search finds that is the first one of its `Regex`.
fn first_search(pattern: &str, text: &str, start: usize) -> Option<Vec<Span>> {
    compile(pattern).search(text.as_bytes(), start).unwrap()
}

/// The searches of several threads look into one new `Regex` at the same time.
#[test]
fn a_new_regex_serves_several_threads() {
    let texts = texts();
    for pattern in LOOKED_INTO {
        let want: Vec<_> = texts.iter().map(|t| first_search(pattern, t, 0)).collect();
        for round in 0..if cfg!(miri) { 1 } else { 50 } {
            let re = compile(pattern);
            let barrier = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for thread in 0..4 {
                    let (re, barrier, texts, want) = (&re, &barrier, &texts, &want);
                    scope.spawn(move || {
                        let mut scratch = Scratch::new();
                        barrier.wait();
                        for i in 0..2 * texts.len() {
                            // some start with the same text, and some with another
                            let i = (i + round * (thread / 2)) % texts.len();
                            let found = re.search_in(&mut scratch, texts[i].as_bytes(), 0);
                            let found = found.unwrap().then(|| spans(&scratch));
                            assert_eq!(found, want[i], "{pattern} {:?}", texts[i]);
                        }
                    });
                }
            });
        }
    }
}

/// One `Scratch` for each `Regex` in turn, of which some are dropped, so that others may take their
/// place in memory, and some searches end with an error.
#[test]
fn a_scratch_goes_from_one_regex_to_another() {
    let kept = LOOKED_INTO.map(compile);
    let slow = compile("(?:(a)|a)*\\1c");
    let long = "a".repeat(40) + "-c";
    let mut scratch = Scratch::new();
    for round in 0..3 {
        for text in &texts() {
            for (i, pattern) in LOOKED_INTO.into_iter().enumerate() {
                let want = first_search(pattern, text, 0);
                for re in [&kept[i], &compile(pattern), &kept[i]] {
                    let found = re.search_in(&mut scratch, text.as_bytes(), 0).unwrap();
                    assert_eq!(found.then(|| spans(&scratch)), want, "{pattern} {text:?}");
                }
            }
            scratch.set_retry_limit_in_match(100);
            let code = slow
                .search_in(&mut scratch, long.as_bytes(), 0)
                .unwrap_err()
                .code;
            assert_eq!(code, -17, "{round}");
            scratch.set_retry_limit_in_match(10_000_000);
        }
    }
}

/// A copy finds the same, whatever searches have found out about the one it was made of.
#[test]
fn a_clone_of_a_used_regex_searches_as_a_new_one() {
    let texts = texts();
    for pattern in LOOKED_INTO {
        let want: Vec<_> = texts.iter().map(|t| first_search(pattern, t, 0)).collect();
        let re = compile(pattern);
        for used in &texts {
            re.search(used.as_bytes(), 0).unwrap();
            for (text, want) in texts.iter().zip(&want) {
                let copy = re.clone();
                for _ in 0..2 {
                    let found = copy.search(text.as_bytes(), 0).unwrap();
                    assert_eq!(found, *want, "{pattern} {text:?} after {used:?}");
                }
            }
        }
    }
}

/// What the callouts have counted is of one search: the next with the same `Scratch` starts anew.
/// The answers are the C library's.
#[test]
fn callouts_count_from_nothing_in_each_search() {
    let mut scratch = Scratch::new();
    for pattern in [
        "a(*MAX{1})",
        "a(*MAX{1})b",
        "(*COUNT[x]{X})a(*CMP{x,==,1})",
        "(*TOTAL_COUNT[x]{X})a(*CMP{x,==,1})",
    ] {
        let re = compile(pattern);
        for search in 0..3 {
            assert!(
                re.search_in(&mut scratch, b"ab", 0).unwrap(),
                "{pattern} {search}"
            );
        }
    }
}

/// `DEFAULT_SUBEXP_CALL_MAX_NEST_LEVEL`: past 20 calls inside each other a call fails, as a
/// mismatch and not an error. The answers are the C library's.
#[test]
fn calls_nest_twenty_deep() {
    let re = compile(r"\A(?<n>\(\g<n>?\))\z");
    let nested = |n: usize| format!("{}{}", "(".repeat(n), ")".repeat(n));
    assert_eq!(
        re.search(nested(20).as_bytes(), 0).unwrap(),
        Some(vec![Some((0, 40)), Some((0, 40))])
    );
    assert_eq!(re.search(nested(21).as_bytes(), 0).unwrap(), None);
}

#[test]
fn a_possessive_loop_ends_where_its_characters_do() {
    // the loop looks for the end of a long run many bytes at a time
    for (pattern, run, stop) in [
        ("x++", "x", "y"),
        ("[a-z]++", "q", "Q"),
        ("[^,]++", "é.", ","),
        ("[^,]++", ".", ","),
        (r"\w++", "aé_9", "-"),
        ("[a-zé]++", "é", "è"),
        ("[a-zé]++", "aaaaaaaaaaaaaaaaaaaaaaaaaaé", "\u{7f}"),
    ] {
        let re = compile(pattern);
        for n in 1..100 {
            let run = run.repeat(n);
            for subject in [
                run.clone(),
                format!("{run}{stop}"),
                format!("{run}{stop}{run}"),
            ] {
                assert_eq!(
                    re.search(subject.as_bytes(), 0).unwrap(),
                    Some(vec![Some((0, run.len()))]),
                    "{pattern} {subject}"
                );
            }
        }
    }
}

#[test]
fn a_possessive_loop_on_a_full_stack_meets_the_limit() {
    // Under ADR-0006, `match_stack_limit` is a safety cap at least as generous as C: a stack
    // within the cap succeeds, and a genuinely deeper stack still returns `-15`.
    let limit = 200;
    for (tail, run) in [("b*+", "bb"), ("[bc]*+", "bcb"), ("c*b", "ccb")] {
        for (n, over) in [(318, false), (400, true)] {
            let re = compile(&format!("{}{tail}", "a?".repeat(n)));
            let subject = format!("{}{run}", "a".repeat(n));
            let mut scratch = Scratch::new();
            scratch.set_match_stack_limit(limit);
            let r = re.search_in(&mut scratch, subject.as_bytes(), 0);
            let want = if over { Err(-15) } else { Ok(true) };
            assert_eq!(r.map_err(|e| e.code), want, "{tail} {n}");
        }
    }
}

/// What is needed is not always where an attempt with a look-behind has found it: in a character
/// that can end after the start. The answers are the C library's.
#[test]
fn a_look_behind_from_inside_a_character() {
    let re = compile(r"\G(?<=[[:^digit:]])İ");
    let mut scratch = Scratch::new();
    let subject = "iGİİ".as_bytes();
    // the first leaves a stack, which the others go on with
    for (start, found) in [(2, true), (3, false), (4, true), (3, false), (5, false)] {
        let r = re.search_in(&mut scratch, subject, start);
        assert_eq!(r.map_err(|e| e.code), Ok(found), "{start}");
    }
}

/// C takes the newline to be the last character when only what is left of one comes after it.
#[test]
fn a_last_line_that_ends_in_a_cut_off_character() {
    let re = compile(r"(?:a|)(?<=(?i:k)|a)a\Z");
    let subject = b"\x80aaaaaaaaaaaaaaaaaa\xe3\x81\xf0\x9faaaaaaaaaaaaaaaaaaaa\n\xa9";
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(3);
    let r = re.search_in(&mut scratch, subject, 0);
    assert_eq!(r.map_err(|e| e.code), Err(-17));
}

/// Backward from a character that is cut off, an attempt may look past the end of the text. A long
/// run has to end where a short one does. The answers are the C library's.
#[test]
fn a_backward_search_from_a_cut_off_character() {
    use oniguruma_rs::exec::{onig_search_with_param, MatchParam};
    use oniguruma_rs::{compile::onig_new, enc::Encoding, syntax::ONIG_SYNTAX_PERL_NG};
    for pattern in [".*+.", "k*+k", "[a-z]*+[a-z]"] {
        let option = ONIG_OPTION_CAPTURE_GROUP;
        let enc = Encoding::Utf8;
        let re = onig_new(pattern.as_bytes(), option, enc, &ONIG_SYNTAX_PERL_NG, 0).unwrap();
        for n in [3, 15, 16, 17, 31, 40, 70] {
            let mut subject = vec![b'k'; n];
            subject.push(0xf0);
            let mut mp = MatchParam::new();
            let r = onig_search_with_param(&re, &subject, n, 0, None, 0, &mut mp);
            assert_eq!(r, Ok(None), "{pattern} {n}");
        }
    }
}

#[test]
fn a_pattern_compiled_for_a_text_that_goes_on_does_not_match_at_its_end() {
    for option in [ONIG_OPTION_NOT_END_STRING, ONIG_OPTION_NOTEOL] {
        for p in [r"ab\z", r"ab\Z", "ab$", r"(ab)\z"] {
            let plain = Regex::new(p.as_bytes(), 0).unwrap();
            assert!(plain.search(b"x ab", 0).unwrap().is_some(), "{p}");
            let re = Regex::new(p.as_bytes(), option).unwrap();
            assert_eq!(re.search(b"x ab", 0).unwrap(), None, "{p}");
        }
    }
}

/// Under ADR-0006, a fused run loop uses a single stack entry and succeeds instead of hitting C's
/// per-character stack limit.
#[test]
fn a_counted_loop_that_takes_nothing_leaves_its_count_on_the_stack() {
    let re = compile("a{0,40}(.*)");
    let subject = [&b"b"[..], &[0xf5; 319]].concat();
    let mut scratch = Scratch::new();
    scratch.set_match_stack_limit(200);
    scratch.set_retry_limit_in_match(100_000);
    let r = re.search_in(&mut scratch, &subject, 0);
    assert_eq!(r.map_err(|e| e.code), Ok(true));
    assert_eq!(scratch.span(0), Some((0, 320)));
}

#[test]
fn a_long_greedy_loop_gives_back_what_it_took() {
    // more rounds than are pushed one by one: one entry of the stack stands for the rest
    for width in ["a", "é", "あ", "aé", "あa"] {
        for n in [1, 15, 16, 17, 18, 40, 400] {
            let run = width.repeat(n);
            for (pattern, tail, want) in [
                ("^.*", "\nb", run.len()),
                ("(?s)^.*", "\nb", run.len() + 2),
                ("^[^,]*", ",b", run.len()),
                ("^(?:.*)[,;]", ",b", run.len() + 1),
                ("^\\w*\\w", ",b", run.len()),
                ("^(?>\\w*),", ",b", run.len() + 1),
                ("^(?=\\w*,).*b", ",b", run.len() + 2),
                ("^(?!\\w*;)\\w*", ",b", run.len()),
            ] {
                let subject = format!("{run}{tail}");
                let mut scratch = Scratch::new();
                let r = compile(pattern).search_in(&mut scratch, subject.as_bytes(), 0);
                assert_eq!(r.map_err(|e| e.code), Ok(true), "{pattern} {width} {n}");
                assert_eq!(scratch.span(0), Some((0, want)), "{pattern} {width} {n}");
            }
        }
    }
}

#[test]
fn a_long_greedy_loop_meets_the_limits_of_its_rounds() {
    // Under ADR-0006, fused greedy loops and memoizable patterns succeed at least whenever C does
    // (and often with much lower limits).
    let run = |pattern: &str, subject: &str, retries: u64, stack: u32| {
        let mut scratch = Scratch::new();
        scratch.set_retry_limit_in_match(retries);
        scratch.set_match_stack_limit(stack);
        compile(pattern)
            .search_in(&mut scratch, subject.as_bytes(), 0)
            .map_err(|e| e.code)
    };
    let subject = "a".repeat(400);
    assert_eq!(run("\\A[ab]*\\b\\B", &subject, 402, 0), Ok(false));
    assert_eq!(run("\\A[ab]*", &subject[..319], 10_000, 200), Ok(true));
    assert_eq!(run("\\A[ab]*", &subject[..320], 10_000, 200), Ok(true));
}

fn span_at_first(pattern: &str, subject: &str) -> Option<(usize, usize)> {
    let re = Regex::new(pattern.as_bytes(), 0).unwrap_or_else(|e| panic!("{pattern}: {e}"));
    let mut scratch = Scratch::new();
    match re
        .search_in(&mut scratch, subject.as_bytes(), 0)
        .map_err(|e| e.code)
    {
        Ok(true) => scratch.span(0),
        Ok(false) => None,
        Err(code) => panic!("{pattern} {subject:?}: {code}"),
    }
}

/// What is known of a match before the search must not hold anything of the part before it. Where
/// it does, the text is taken to need more than it does. `tools/cases/search_hints.txt` compares
/// the same and more with C.
#[test]
fn a_part_that_is_not_looked_into_leaves_no_hint_of_the_one_before() {
    for (pattern, subject, want) in [
        // a group that is reached for the sixth time
        (
            "\\g<i>\\g<i>\\g<i>\\g<i>\\g<i>\\Z(?<i>[ab\n])",
            "-ababa\n",
            Some((1, 7)),
        ),
        (
            "\\g<i>\\g<i>\\g<i>\\g<i>\\g<i>xyz(?<i>[ab])",
            "-abababxyzb",
            Some((2, 11)),
        ),
        // none, or perhaps none, of it
        ("xyz(?<n>abc){0}[a-c]", "-xyzb", Some((1, 5))),
        ("xyz(?:abc|bd)*[a-c]", "-xyzb", Some((1, 5))),
        ("xyz[ab]*c", "-xyzc", Some((1, 5))),
        // with one of two ways, and with nothing where there is no second
        ("xyz(?((?=a))ab|cd)", "-xyzcd", Some((1, 6))),
        ("xyz(?((?=a))ab|xy)", "-xyzab", Some((1, 6))),
        ("xyz(?((?=a))ab)", "-xyz", Some((1, 4))),
        // a condition that asks for a group takes nothing, whatever the group took
        ("(?=(a..)?)(?(1)a|bcde)xyz", "axyz", Some((0, 4))),
        // a class of characters of more than a byte
        ("[^a]?xyz", "éxyz", Some((0, 5))),
        ("[^a]?[^b]?xyz", "ééxyz", Some((0, 7))),
        // the string after something else has other cases too
        ("[0-9](?i:abc)", "-1aBC", Some((1, 5))),
        ("(?i:[0-9]k)", "1\u{212a}", Some((0, 4))),
    ] {
        assert_eq!(span_at_first(pattern, subject), want, "{pattern}");
    }
}

/// An alternation goes to the first branch that can start with the byte, and on from there.
#[test]
fn an_alternation_takes_the_first_branch_that_matches() {
    let sets: [&[&str]; 6] = [
        &["[ab]x", "ay", "bz", "[a-d]w"],
        &["ax", "[ab]y", "az", "b"],
        &["a", "[ab]x", "ay", "[^a]z"],
        &["[^ab]x", "a", "é", "[a-z]w"],
        &["ax", "bx", "cx", "", "ay"],
        &["\\wx", "a", "\\W", "d"],
    ];
    for branches in sets {
        let all = format!("\\A(?:{})", branches.join("|"));
        for first in ["a", "b", "c", "d", "é", "-", "\0", "~"] {
            for second in ["", "x", "y", "z", "w"] {
                let subject = format!("{first}{second}");
                let one = |b: &&str| span_at_first(&format!("\\A(?:{b})"), &subject);
                let want = branches.iter().find_map(one);
                assert_eq!(span_at_first(&all, &subject), want, "{all} {subject:?}");
            }
        }
    }
}

/// Of many attempts in a row, one after the first goes back often: it is that one that is made again
/// in another way, not the one that they started with.
#[test]
fn an_attempt_among_many_is_made_again_where_it_was() {
    for (pattern, before) in [("(?i)(?:ab|a)*$", "a\n"), ("(?i)(?:ab|a)*?c?$", "ac")] {
        let at = 8 * before.len();
        let subject = before.repeat(8) + &"a".repeat(70);
        let re = compile(pattern);
        let mut scratch = Scratch::new();
        for _ in 0..3 {
            let r = re.search_in(&mut scratch, subject.as_bytes(), 0);
            let want = (true, Some((at, subject.len())));
            assert_eq!((r.unwrap(), scratch.span(0)), want, "{pattern}");
        }
    }
}

/// A table that gives a class no character of more than a byte leaves it those that it has.
#[test]
fn a_class_keeps_its_characters_when_a_table_adds_none() {
    for pattern in [
        "[é\\p{ASCII}]",
        "[éあ\\p{ASCII}]",
        "[あé[:ascii:]]",
        "[é\\x{0}-\\x{7f}]",
    ] {
        for subject in ["é", "a"] {
            let want = Some((0, subject.len()));
            assert_eq!(span_at_first(pattern, subject), want, "{pattern}");
        }
        assert_eq!(span_at_first(pattern, "ü"), None, "{pattern}");
    }
}

/// A range from ASCII on sets the bits of all bytes from 0x80 on, though they are parts of
/// characters: a negated class may take characters that start with them.
#[test]
fn a_negated_class_with_a_range_from_ascii_on_takes_what_is_past_it() {
    for (pattern, subject, want) in [
        ("[^a-é]?", "あ", Some((0, 3))),
        ("[^a-ÿ]+", "aあ", Some((1, 4))),
        ("[^a-é]?", "é", Some((0, 0))),
    ] {
        assert_eq!(span_at_first(pattern, subject), want, "{pattern}");
    }
}

/// A round that takes nothing but gives a group a new value is not the last one.
#[test]
fn an_empty_round_that_sets_a_group_goes_on() {
    for (pattern, subject, want) in [
        ("(?:()|())*\\1\\2", "", Some((0, 0))),
        ("(?:\\1a|()|())*\\2b", "b", Some((0, 1))),
        ("(?:()|()|())*\\3\\1", "a", Some((0, 0))),
    ] {
        assert_eq!(span_at_first(pattern, subject), want, "{pattern}");
    }
}

/// Inline capture spans (`<= 7` groups), spilling to heap (`>= 8` groups), and `one_pass`
/// `Mode::ALL` inline `Back` spilling past 16 entries all preserve spans, names, and limits.
#[test]
fn inline_scratch_and_back_spills_preserve_behaviour() {
    let re7 = compile("(?<a>a)(b)(c)(d)(e)(f)(?<a>g)");
    let re8 = compile("(a)(b)(c)(d)(e)(f)(g)(h)");
    let re2 = compile("(?<x>a)(?<x>b)?");
    let mut sc = Scratch::new();
    assert!(sc.is_empty());
    assert_eq!(sc.len(), 0);
    assert_eq!(sc.span(0), None);

    // 7 groups fits inline.
    assert!(re7.search_in(&mut sc, b"abcdefg", 0).unwrap());
    assert!(!sc.is_empty());
    assert_eq!(sc.len(), 8);
    assert_eq!(sc.span(0), Some((0, 7)));
    assert_eq!(sc.span(7), Some((6, 7)));
    assert_eq!(sc.span(8), None);
    assert_eq!(re7.name_to_backref_number(b"a", Some(&sc)).unwrap(), 7);

    // Clone preserves inline spans independently.
    let cloned = sc.clone();
    assert_eq!(cloned.len(), 8);
    assert_eq!(cloned.span(7), Some((6, 7)));

    // Search past end of subject still clears/updates len to the pattern's span count.
    assert!(!re2.search_in(&mut sc, b"ab", 10).unwrap());
    assert_eq!(sc.len(), 3);
    assert_eq!(sc.span(0), None);

    // 8 groups spills to heap and stays consistent across smaller subsequent patterns.
    assert!(re8.search_in(&mut sc, b"abcdefgh", 0).unwrap());
    assert_eq!(sc.len(), 9);
    assert_eq!(sc.span(8), Some((7, 8)));
    assert!(re2.search_in(&mut sc, b"a", 0).unwrap());
    assert_eq!(sc.len(), 3);
    assert_eq!(sc.span(1), Some((0, 1)));
    assert_eq!(sc.span(2), None);
    assert_eq!(re2.name_to_backref_number(b"x", Some(&sc)).unwrap(), 1);
    assert_eq!(cloned.span(7), Some((6, 7)));

    // Mode::ALL inline Back buffer (16 entries): exercise <= 16, exact boundary, > 16 spill,
    // and matching against `force_full()` with tight stack limits.
    let nested = compile(r"(?<n>\((?:[^()]|\g<n>)*\))");
    for depth in [1usize, 8, 16, 17, 20] {
        let s = format!("{}x{}", "(".repeat(depth), ")".repeat(depth));
        let mut sc = Scratch::new();
        for _ in 0..4 {
            assert!(nested.search_in(&mut sc, s.as_bytes(), 0).unwrap());
            assert_eq!(sc.span(0), Some((0, s.len())));
        }
    }
    // Ambiguous body inside called group pushes > 350 Back entries (past C's 320 alloca-doubling floor).
    let ambig_call = compile(r"(?<n>\((?:a|ab|\g<n>)*\))");
    let deep_back = format!("({}x)", "a".repeat(400));
    let mut sc = Scratch::new();
    sc.set_match_stack_limit(350);
    for _ in 0..4 {
        let err = ambig_call
            .search_in(&mut sc, deep_back.as_bytes(), 0)
            .unwrap_err()
            .code;
        assert_eq!(err, oniguruma_rs::error::ONIGERR_MATCH_STACK_LIMIT_OVER);
    }
}

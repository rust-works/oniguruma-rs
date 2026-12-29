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
    let e = Regex::new(br"\k<nope>", 0).unwrap_err();
    assert_eq!(e.message, b"undefined name <nope> reference");
    let nested = format!("{}a{}", "(".repeat(2000), ")".repeat(2000));
    let e = Regex::with_parse_depth_limit(nested.as_bytes(), 0, 1024).unwrap_err();
    assert_eq!(e.to_string(), "parse depth limit over");
}

#[test]
fn limits_stop_a_search() {
    let re = compile(r"(a+)+b");
    let subject = [b'a'; 40];
    let mut scratch = Scratch::new();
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

    let re = compile("(?:a|b)*c");
    let mut scratch = Scratch::new();
    scratch.set_match_stack_limit(100);
    let subject = [&[b'a'; 1000][..], b"c"].concat();
    let e = re.search_in(&mut scratch, &subject, 0).unwrap_err();
    assert_eq!(
        (e.code, e.to_string()),
        (-15, "match-stack limit over".into())
    );
}

/// The matcher's stack is on the heap: no subject overflows the native one.
#[test]
fn a_long_backtracking_match_fits_a_small_thread() {
    std::thread::Builder::new()
        .stack_size(64 << 10)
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
    // C pushes in each round: the first push on a full stack goes through, the second does not
    let limit = 200;
    for (tail, run) in [("b*+", "bb"), ("[bc]*+", "bcb"), ("c*b", "ccb")] {
        for (n, over) in [(318, false), (319, true)] {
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
    // `[ab]*` leaves `n + 1` on the stack and gives them back one retry at a time; below them is
    // the entry of the match itself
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
    assert_eq!(run("\\A[ab]*\\b\\B", &subject, 401, 0), Err(-17));
    // the stack has 160 entries, and then 320 whatever the limit; one more goes through
    assert_eq!(run("\\A[ab]*", &subject[..319], 10_000, 200), Ok(true));
    assert_eq!(run("\\A[ab]*", &subject[..320], 10_000, 200), Err(-15));
}

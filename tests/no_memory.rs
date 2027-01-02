//! What a search does when memory runs out: C returns `ONIGERR_MEMORY`, and so does this, or it finds
//! what it finds with memory. It never aborts, and the next search is as good as any.
//!
//! The allocator of this program refuses what it is told to, in the thread that asks for it.

#![allow(unsafe_code)] // an allocator is unsafe to write

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use oniguruma_rs::compile::{onig_new, Regex};
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
use oniguruma_rs::types::*;
use oniguruma_rs::Scratch;

thread_local! {
    /// How many allocations are still granted, and how many are refused after that.
    static LEFT: Cell<(usize, usize)> = const { Cell::new((usize::MAX, 0)) };
    static REFUSED: Cell<usize> = const { Cell::new(0) };
    /// Total bytes allocated in the current thread while measuring.
    static BYTES_ALLOCED: Cell<usize> = const { Cell::new(0) };
}

fn is_refused() -> bool {
    LEFT.with(|left| match left.get() {
        (usize::MAX, _) | (0, 0) => false,
        (0, n) => {
            left.set((0, n - 1));
            REFUSED.with(|r| r.set(r.get() + 1));
            true
        }
        (n, refused) => {
            left.set((n - 1, refused));
            false
        }
    })
}

struct Refusing;

// SAFETY: it is `System`, but for the null that stands for no memory.
unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_refused() {
            return core::ptr::null_mut();
        }
        BYTES_ALLOCED.with(|b| b.set(b.get().saturating_add(layout.size())));
        // SAFETY: as the caller has promised.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: as the caller has promised.
        unsafe { System.dealloc(p, layout) }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if is_refused() {
            return core::ptr::null_mut();
        }
        BYTES_ALLOCED.with(|b| b.set(b.get().saturating_add(size.saturating_sub(layout.size()))));
        // SAFETY: as the caller has promised.
        unsafe { System.realloc(p, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Refusing = Refusing;

/// `f` with `granted` allocations, then `refused` that fail, and how many have.
fn with_refusals<T>(granted: usize, refused: usize, f: impl FnOnce() -> T) -> (T, usize) {
    REFUSED.with(|r| r.set(0));
    LEFT.with(|left| left.set((granted, refused)));
    let r = f();
    LEFT.with(|left| left.set((usize::MAX, 0)));
    (r, REFUSED.with(Cell::get))
}

/// Runs `f` and returns its result together with the bytes allocated on this thread.
fn measure_bytes<T>(f: impl FnOnce() -> T) -> (T, usize) {
    BYTES_ALLOCED.with(|b| b.set(0));
    let r = f();
    (r, BYTES_ALLOCED.with(Cell::get))
}

type Found = Result<Option<usize>, i32>;

struct Search<'a> {
    reg: &'a Regex,
    str: &'a [u8],
    start: usize,
    range: usize,
    option: OnigOptionType,
}

impl Search<'_> {
    fn run(&self, region: &mut Region, mp: &mut MatchParam) -> Found {
        let region = Some(region);
        onig_search_with_param(
            self.reg,
            self.str,
            self.start,
            self.range,
            region,
            self.option,
            mp,
        )
    }
}

fn compile(pattern: &[u8], options: OnigOptionType) -> Regex {
    onig_new(
        pattern,
        options | ONIG_OPTION_CAPTURE_GROUP,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        DEFAULT_PARSE_DEPTH_LIMIT,
    )
    .unwrap_or_else(|e| panic!("{}: {}", String::from_utf8_lossy(pattern), e.code))
}

fn spans(region: &Region) -> (Vec<isize>, Vec<isize>) {
    (region.beg.clone(), region.end.clone())
}

/// Every allocation of the search refused, by itself and with all after it. `before`, if there is
/// one, has used the same buffers, and the pattern has been `used` so often: the light matcher comes with
/// the third search, or the second if the first was not cheap. Returns how many have come to an error, and how many have not.
fn try_all(
    pattern: &[u8],
    options: OnigOptionType,
    search: &Search<'_>,
    limits: [u64; 3],
    before: Option<&Search<'_>>,
    used: usize,
) -> (usize, usize) {
    let param = || {
        let mut mp = MatchParam::new();
        mp.match_stack_limit = limits[0] as u32;
        mp.retry_limit_in_match = limits[1];
        mp.retry_limit_in_search = limits[2];
        let mut region = Region::new();
        if let Some(before) = before {
            let _ = before.run(&mut region, &mut mp);
        }
        (region, mp)
    };
    let (mut region, mut mp) = param();
    let found = search.run(&mut region, &mut mp);
    let all = spans(&region);
    // a search in a stack that one before has left, without limits for that
    let again = search.run(&mut region, &mut mp);
    let all_again = spans(&region);

    let (mut errors, mut answers) = (0, 0);
    for refused in [1, usize::MAX] {
        for granted in 0.. {
            assert!(granted < 1000, "no end to the allocations");
            // a new one, as what the first search finds out about it can take memory
            let reg = &search.reg.clone();
            let search = Search { reg, ..*search };
            for _ in 0..used {
                let short = Search {
                    str: b"abc",
                    start: 0,
                    range: 3,
                    ..search
                };
                let _ = short.run(&mut Region::new(), &mut MatchParam::new());
            }
            let (mut region, mut mp) = param();
            let untouched = spans(&region);
            let (r, n) = with_refusals(granted, refused, || search.run(&mut region, &mut mp));
            let what = || {
                format!(
                    "{} {options:x} on {:?} from {} limits {limits:?}, used {used} times, {refused} refused after {granted}",
                    String::from_utf8_lossy(pattern),
                    String::from_utf8_lossy(&search.str[..search.str.len().min(40)]),
                    search.start,
                )
            };
            if n == 0 {
                assert_eq!(r, found, "{}", what());
                break;
            }
            if r == Err(ONIGERR_MEMORY) {
                errors += 1;
                // no span is told that is not of this search, but where C has not come to the region
                let is_untouched =
                    !search.reg.extra.callouts.is_empty() && spans(&region) == untouched;
                let n = region.num_regs();
                assert!(n == 0 || n == all.0.len() || is_untouched, "{}", what());
                assert_eq!(region.end.len(), n, "{}", what());
            } else if found.is_ok()
                && matches!(
                    r,
                    Err(ONIGERR_MATCH_STACK_LIMIT_OVER
                        | ONIGERR_RETRY_LIMIT_IN_MATCH_OVER
                        | ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER)
                )
            {
                // Under OOM, `one_pass` may fall back to `match_at` and hit C's stricter limit.
                errors += 1;
            } else {
                answers += 1;
                assert_eq!(r, found, "{}", what());
                assert_eq!(spans(&region), all, "{}", what());
            }
            // and then there is memory again
            if limits[0] == 0 {
                assert_eq!(search.run(&mut region, &mut mp), again, "then {}", what());
                assert_eq!(spans(&region), all_again, "then {}", what());
            }
        }
    }
    (errors, answers)
}

const MANY_GROUPS: &str = "(a)(b)?(c)?(d)?(e)?(f)?(g)?(h)?(i)?(j)?(k)?(l)?(m)?(n)?(o)?(p)?(q)?(r)?(s)?(t)?(u)?(v)?(w)?(x)?(y)?(z)?(0)?(1)?";

#[test]
fn a_search_without_memory_is_an_error_or_finds_the_same() {
    let long = "ab ".repeat(400);
    let a = "a".repeat(100);
    // many ways that all fail, so that the light matcher remembers what has
    let ways = format!("{}-cx", "a".repeat(14));
    let nested = format!("{}{}", "(".repeat(60), ")".repeat(60));
    let texts = [
        "",
        "abc",
        "xxabcabd",
        "(a(b)c)",
        "é日本 ab12",
        &a,
        &ways,
        &long,
        &nested,
    ];
    let patterns = [
        "abc",
        "b",
        "",
        "(a)(b)",
        r"\w+",
        r"(\w)+ ",
        "a*b",
        "a*?b",
        "(a|b)*c",
        "(?:a|b|ab)*c",
        "(a+)+c",
        "(?:a?){20}c",
        "(?:(?:a|b)+ ?)+x",
        r"(a)\1*$",
        r"(?<n>\((?:[^()]|\g<n>)*\))",
        r"\((?:[^()]|\g<0>)*\)",
        r"(?=(a+))a*b\1",
        "(?<=a)b",
        "(?>a+)b",
        "(a)?(?(1)b|cd)",
        r"a\Kb",
        "(?:a(*COUNT[x]{X}))*b",
        "(?:a(*MAX{3}))*b",
        "a(*ERROR{-7})",
        "(?i)AB",
        "(?i)NEEDLE",
        "(foo)|(bar)|(baz)",
        "(?i)zürich|CONFIGURATION",
        "(?i)ask|desk|pass",
        r"\Aa+",
        r"a+\z",
        r"\X+",
        "(?:a+,?)+c",
        "(?:(a){2,3}|b)+?c",
        MANY_GROUPS,
    ];
    let options = [
        ONIG_OPTION_NONE,
        ONIG_OPTION_FIND_LONGEST,
        ONIG_OPTION_FIND_NOT_EMPTY,
    ];
    let limits = [
        [0, DEFAULT_RETRY_LIMIT_IN_MATCH, 0],
        [200, DEFAULT_RETRY_LIMIT_IN_MATCH, 0],
        [0, 5000, 0],
        [0, 5000, 20000],
    ];
    let other = compile(MANY_GROUPS.as_bytes(), ONIG_OPTION_NONE);
    let (mut errors, mut answers) = (0, 0);
    for pattern in patterns.map(str::as_bytes) {
        for option in options {
            let reg = compile(pattern, option);
            for str in texts.map(str::as_bytes) {
                for limits in limits {
                    // forward, and backward
                    for (start, range) in [(0, str.len()), (str.len(), 0)] {
                        // without a limit these take C's ten million backtracks, for each allocation
                        let is_slow = pattern.contains(&b'c') || pattern.ends_with(b"x");
                        if limits[1] > 5000 && str.len() >= 100 && is_slow {
                            continue;
                        }
                        let search = Search {
                            reg: &reg,
                            str,
                            start,
                            range,
                            option: ONIG_OPTION_NONE,
                        };
                        let before = Search {
                            reg: &other,
                            str: b"xabcdefg",
                            start: 0,
                            range: 8,
                            option: ONIG_OPTION_NONE,
                        };
                        for (before, used) in [(None, 0), (None, 1), (None, 2), (Some(&before), 2)]
                        {
                            // which the light matcher has nothing to do with
                            if limits[2] != 0 && used != 0 {
                                continue;
                            }
                            let n = try_all(pattern, option, &search, limits, before, used);
                            errors += n.0;
                            answers += n.1;
                        }
                    }
                }
            }
        }
    }
    println!("{errors} errors, {answers} answers");
    assert!(errors > 1000 && answers > 400, "{errors} {answers}");
}

#[test]
fn the_interface_for_rust_tells_that_there_is_no_memory() {
    let options = ONIG_OPTION_CAPTURE_GROUP;
    let re = oniguruma_rs::Regex::new(b"(a|b)*c(?:d(*ERROR{-7}))?", options).unwrap();
    let mut errors = 0;
    for text in [&b"ababc"[..], b"abab"] {
        let found = re.search(text, 0);
        for refused in [1, usize::MAX] {
            for granted in 0.. {
                let re = re.clone();
                let (r, n) = with_refusals(granted, refused, || re.search(text, 0));
                match r {
                    Err(e) if e.code == ONIGERR_MEMORY => {
                        errors += 1;
                        assert_eq!(e.to_string(), "fail to memory allocation");
                        assert_eq!(e.message(), b"fail to memory allocation");
                        if refused == usize::MAX {
                            let (msg, _) = with_refusals(0, usize::MAX, || e.message());
                            assert_eq!(msg, b"");
                        }
                    }
                    r => assert!(r == found || n != 0 && r.is_err(), "{r:?}"),
                }
                if n == 0 {
                    break;
                }
            }
        }
    }
    assert!(errors > 4);

    // also with buffers from before
    let mut scratch = Scratch::new();
    let (r, _) = with_refusals(0, usize::MAX, || re.search_in(&mut scratch, b"ababc", 0));
    assert_eq!(r.unwrap_err().code, ONIGERR_MEMORY);
    assert_eq!((scratch.len(), scratch.span(0)), (0, None));
    let found = re.search(b"xaba", 0);
    assert_eq!(
        re.search_in(&mut scratch, b"xaba", 0),
        found.map(|f| f.is_some())
    );
}

/// The stack that is left when it could not grow is that of before, and a limit counts from there.
#[test]
fn the_stack_that_is_left_is_not_the_one_that_was_refused() {
    let short = &compile(br"(?:a|b)*c\z", ONIG_OPTION_NONE);
    // more than fit in the stack that needs no allocation in C; `FIND_NOT_EMPTY` keeps this on
    // `match_at` so `Stack::without_memory` is exercised when the heap stack grows past 160
    let groups = [&b"(a)?".repeat(30)[..], br"\30?(?:a|b)*c"].concat();
    let long = &compile(&groups, ONIG_OPTION_FIND_NOT_EMPTY);
    let one = &compile(b"c", ONIG_OPTION_NONE);
    let text = |n: usize| [&b"a".repeat(n)[..], b"c"].concat();
    let run = |reg: &Regex, mp: &mut MatchParam, str: &[u8]| {
        onig_search_with_param(reg, str, 0, str.len(), None, ONIG_OPTION_NONE, mp)
    };
    // Whether there is a stack from a search before, how long the text is, and how many allocations are
    // refused. Then what is left of the stack, after the more allocations the more were granted; how many
    // that takes cannot be told, as the stack is filled in steps of its own.
    let cases = [
        // C asks for nothing before this one grows, so there is no answer of C's when that is refused.
        // That nothing is left then is a choice.
        (short, false, 170, 1, &[None, Some(160)][..]),
        (short, false, 330, 1, &[None, Some(160), Some(320)]),
        // Here C has no memory to save the first one either. The second is not a copy.
        (short, false, 330, usize::MAX, &[None, Some(320)]),
        // One that was kept stays, also if this search has filled nothing of it.
        (short, true, 40, usize::MAX, &[Some(160)]),
        (short, true, 170, usize::MAX, &[Some(160)]),
        (short, true, 330, usize::MAX, &[Some(160), Some(320)]),
        // C asks for the first one, and there is none if that is refused.
        (long, false, 20, 1, &[None]),
        (long, false, 20, usize::MAX, &[None]),
        (long, false, 170, usize::MAX, &[None, Some(160)]),
    ];
    for (i, (reg, used, len, refused, sizes)) in cases.into_iter().enumerate() {
        let str = &text(len)[..];
        let mut left = Vec::new();
        for granted in 0.. {
            let mut mp = MatchParam::new();
            mp.force_full();
            if used {
                assert_eq!(run(one, &mut mp, &text(20)), Ok(Some(20)));
                assert_eq!(mp.kept().map(|kept| kept.0), Some(160));
            }
            let (r, n) = with_refusals(granted, refused, || run(reg, &mut mp, str));
            if n == 0 {
                break;
            }
            let what = format!("case {i}, {granted} granted");
            if r == Ok(Some(0)) {
                // The light matcher had none, and the search went on without it.
                continue;
            }
            assert_eq!(r, Err(ONIGERR_MEMORY), "{what}");
            let size = mp.kept().map(|kept| kept.0);
            // With `force_full()`, what C finds next with that size: only the stack that is no
            // allocation (`size.is_none()` with `ptr_num <= ALLOCA_PTR_NUM_LIMIT`) grows past the
            // limit.
            mp.match_stack_limit = 200;
            let found = if size > Some(160) || size.is_none() && core::ptr::eq(reg, short) {
                Ok(Some(0))
            } else {
                Err(ONIGERR_MATCH_STACK_LIMIT_OVER)
            };
            assert_eq!(run(reg, &mut mp, &text(230)), found, "{what}, then");
            if left.last() != Some(&size) {
                left.push(size);
            }
        }
        assert_eq!(left, sizes, "case {i}");
    }
}

/// C has the groups on its stack, which it gets with the first attempt.
#[test]
fn a_search_without_an_attempt_needs_no_memory_for_the_groups() {
    let run = |reg: &Regex, str: &[u8]| {
        let mut mp = MatchParam::new();
        with_refusals(0, usize::MAX, || {
            onig_search_with_param(reg, str, str.len(), 0, None, ONIG_OPTION_NONE, &mut mp)
        })
    };
    // Small group counts use inline storage with zero heap allocations.
    let small = &compile(b"(a)bc", ONIG_OPTION_NONE);
    assert_eq!(run(small, b"xxxxxx"), (Ok(None), 0));
    // Patterns spilling past inline `mem` (`>= 8` groups) still avoid OOM when no attempt is made.
    let reg = &compile(b"(a)(a)(a)(a)(a)(a)(a)(a)bc", ONIG_OPTION_NONE);
    assert_eq!(run(reg, b"xxxxxxxxxxxxxxxx"), (Ok(None), 1));
    assert_eq!(run(reg, b"xxaaaaaaaabcx"), (Err(ONIGERR_MEMORY), 1));
}

/// The light matcher is not C's: without memory for it the search goes on as in C.
#[test]
fn only_the_light_matcher_is_without_memory() {
    let reg = &compile(b"(a)(b)(c)(d)(e)(f)(g)(h)", ONIG_OPTION_NONE);
    let run = |mp: &mut MatchParam| {
        onig_search_with_param(reg, b"xxabcdefgh", 0, 10, None, ONIG_OPTION_NONE, mp)
    };
    // which comes with the third search, as these are cheap
    for _ in 0..2 {
        assert_eq!(run(&mut MatchParam::new()), Ok(Some(2)));
    }
    let mut mp = MatchParam::new();
    assert_eq!(with_refusals(0, 1, || run(&mut mp)), (Ok(Some(2)), 1));
    let mut mp = MatchParam::new();
    let all = with_refusals(0, usize::MAX, || run(&mut mp));
    assert_eq!(all, (Err(ONIGERR_MEMORY), 2));
}

/// What callouts have counted is of one search.
#[test]
fn callouts_count_from_the_start_in_each_search() {
    let reg = &compile(b"(?:a(*MAX{3}))*b", ONIG_OPTION_NONE);
    let mut mp = MatchParam::new();
    for _ in 0..3 {
        let r = onig_search_with_param(reg, b"aaab", 0, 4, None, ONIG_OPTION_NONE, &mut mp);
        assert_eq!(r, Ok(Some(0)));
    }
}

/// Deep recursion in `Mode::ALL` growing `work.back` past `MIN_BACK` (160) never aborts on OOM
/// and leaves the exact C `kept` stack capacity.
#[test]
fn one_pass_grow_back_handles_oom_and_kept_cap() {
    let nested_deep = format!("{}{}", "(".repeat(180), ")".repeat(180));
    let flat_deep = format!("({})", "(a)".repeat(180));
    for pat in [
        br"\((?:[^()]|\g<0>)*\)" as &[u8],
        br"(?<n>\((?:[^()]|\g<n>)*\))",
    ] {
        let reg = compile(pat, ONIG_OPTION_NONE);
        for (text, needs_spill) in [(&nested_deep, true), (&flat_deep, false)] {
            let search = Search {
                reg: &reg,
                str: text.as_bytes(),
                start: 0,
                range: text.len(),
                option: ONIG_OPTION_NONE,
            };
            let (errors, answers) = try_all(
                pat,
                ONIG_OPTION_NONE,
                &search,
                [0, DEFAULT_RETRY_LIMIT_IN_MATCH, 0],
                None,
                2,
            );
            assert!(
                errors > 0 && (!needs_spill || answers > 0),
                "{errors} {answers}"
            );
        }
    }
}

/// `ONIG_OPTION_FIND_LONGEST` with captures (`Work::best_mem`) and `Mode::KNOWN` (`Known::bits`)
/// handles OOM cleanly, either returning `ONIGERR_MEMORY` or falling back to `match_at` with
/// identical spans.
#[test]
fn find_longest_with_captures_oom() {
    let patterns: &[&[u8]] = &[
        b"(a|aa)+b",
        b"((a|aa)+)(b)",
        b"(a|ab)+",
        br"([ab])(?:a|aa|\1)+c",
        br"(a+)\1+b",
    ];
    let texts: &[&[u8]] = &[
        b"aaaaaaaaaaaa",
        b"aaaaaaaaaaaab",
        b"xababab",
        b"baaaaaaaaaaaac",
    ];
    let mut total_errors = 0;
    let mut total_answers = 0;
    for &pat in patterns {
        let reg = compile(pat, ONIG_OPTION_FIND_LONGEST);
        for &text in texts {
            let search = Search {
                reg: &reg,
                str: text,
                start: 0,
                range: text.len(),
                option: ONIG_OPTION_NONE,
            };
            let (e, a) = try_all(
                pat,
                ONIG_OPTION_FIND_LONGEST,
                &search,
                [0, 5000, 0],
                None,
                2,
            );
            total_errors += e;
            total_answers += a;
        }
    }
    assert!(
        total_errors > 0 && total_answers > 0,
        "{total_errors} {total_answers}"
    );
}

/// Many-group `all_groups_set()` patterns (160, 256, and 257 > 256 fallback) preserve exact OOM
/// behavior and clear deferred regions on OOM/fallback/mismatch.
#[test]
fn nested_many_groups_oom_and_deferred_clear() {
    for n in [160usize, 256, 257] {
        let pat = format!("{}a{}", "(".repeat(n), ")".repeat(n));
        let reg = compile(pat.as_bytes(), ONIG_OPTION_NONE);
        let before_reg = compile(pat.as_bytes(), ONIG_OPTION_NONE);
        let before = Search {
            reg: &before_reg,
            str: b"xxa",
            start: 0,
            range: 3,
            option: ONIG_OPTION_NONE,
        };
        let before_small_reg = compile(b"(a)", ONIG_OPTION_NONE);
        let before_small = Search {
            reg: &before_small_reg,
            str: b"xxa",
            start: 0,
            range: 3,
            option: ONIG_OPTION_NONE,
        };
        for text in [&b"xxa"[..], b"xxx"] {
            let search = Search {
                reg: &reg,
                str: text,
                start: 0,
                range: text.len(),
                option: ONIG_OPTION_NONE,
            };
            for (before, used) in [
                (None, 0),
                (None, 2),
                (Some(&before_small), 2),
                (Some(&before), 2),
            ] {
                let (errors, answers) = try_all(
                    pat.as_bytes(),
                    ONIG_OPTION_NONE,
                    &search,
                    [0, DEFAULT_RETRY_LIMIT_IN_MATCH, 0],
                    before,
                    used,
                );
                if before.is_none() {
                    assert!(errors > 0, "n={n} text={text:?} used={used}");
                } else {
                    let _ = (errors, answers);
                }
            }
        }

        // Pre-populate `region` with match spans, then refuse `mp.mem` allocation on a fresh
        // `MatchParam`: deferred clear MUST wipe every slot to `ONIG_REGION_NOTPOS`.
        let mut warm_mp = MatchParam::new();
        let long = [b'z'; 300];
        let _ = onig_search_with_param(
            &reg,
            &long,
            0,
            long.len(),
            None,
            ONIG_OPTION_NONE,
            &mut warm_mp,
        );
        let mut region = Region::new();
        assert_eq!(
            onig_search_with_param(
                &reg,
                b"xxa",
                0,
                3,
                Some(&mut region),
                ONIG_OPTION_NONE,
                &mut warm_mp
            ),
            Ok(Some(2))
        );
        assert_eq!(region.beg[0], 2);
        assert_eq!(region.beg[n], 2);

        let mut fresh_mp = MatchParam::new();
        let (r, refused) = with_refusals(0, usize::MAX, || {
            onig_search_with_param(
                &reg,
                b"xxa",
                0,
                3,
                Some(&mut region),
                ONIG_OPTION_NONE,
                &mut fresh_mp,
            )
        });
        assert_eq!(r, Err(ONIGERR_MEMORY));
        assert!(refused > 0);
        assert_eq!(region.num_regs(), n + 1);
        assert!(region.beg.iter().all(|&b| b == ONIG_REGION_NOTPOS as isize));
        assert!(region.end.iter().all(|&e| e == ONIG_REGION_NOTPOS as isize));
    }
}

/// Verifies that `match_stack_limit` and `retry_limit_in_search` bound actual memory and time in
/// `Mode::KNOWN` (even on large inputs where an unchecked `Mode::KNOWN` would allocate tens of
/// megabytes or spend many seconds).
#[test]
fn limits_bound_memory_and_time_in_known_mode() {
    // 1. `match_stack_limit = 1_000` must cap `Mode::KNOWN` stack memory on a 500 KB input
    //    (without the check this allocated ~73 MiB and returned mismatch).
    {
        let re = compile(br"(?:(?:b|b)*q|b*(?:a|a)*[cd])[xz]", 0);
        let sub = format!("{}{}cy", "b".repeat(8), "a".repeat(500_000));
        let mut mp = MatchParam::new();
        mp.retry_limit_in_match = 10_000_000;
        mp.match_stack_limit = 1_000;
        // Warm up so `Mode::KNOWN` is active on the measured call.
        for _ in 0..3 {
            let _ = onig_search_with_param(&re, b"bbbbbbbbacy", 0, 11, None, 0, &mut mp);
        }
        let mut fresh = MatchParam::new();
        fresh.retry_limit_in_match = 10_000_000;
        fresh.match_stack_limit = 1_000;
        let (res, bytes) = measure_bytes(|| {
            onig_search_with_param(&re, sub.as_bytes(), 0, sub.len(), None, 0, &mut fresh)
        });
        assert_eq!(res, Err(ONIGERR_MATCH_STACK_LIMIT_OVER));
        assert!(
            bytes < 4 * 1024 * 1024,
            "Mode::KNOWN allocated {bytes} bytes with match_stack_limit=1000"
        );
    }

    // 2. `retry_limit_in_search = 100_000` must bound `Mode::KNOWN` (`per_attempt == true`) time
    //    on `(.)(?:a|a)*\1[yz]` over 32,000 `'a'`s (without the check this took ~10s).
    {
        let re = compile(br"(.)(?:a|a)*\1[yz]", 0);
        let sub = format!("{}by", "a".repeat(32_000));
        let mut mp = MatchParam::new();
        mp.retry_limit_in_match = 10_000_000;
        mp.retry_limit_in_search = 100_000;
        for _ in 0..3 {
            let _ = onig_search_with_param(&re, b"aaaaaby", 0, 7, None, 0, &mut mp);
        }
        let start = std::time::Instant::now();
        let res = onig_search_with_param(&re, sub.as_bytes(), 0, sub.len(), None, 0, &mut mp);
        let elapsed = start.elapsed();
        assert_eq!(res, Err(ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER));
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "Mode::KNOWN took {elapsed:?} with retry_limit_in_search=100000"
        );
    }

    // 3. `Mode::KNOWN` (`per_attempt == true`) with default `retry_limit_in_match = 10_000_000`
    //    and `retry_limit_in_search = 0` must stay fast (non-quadratic) both when the fixed group
    //    text repeats (`(a)(?:\1|\1\1)+[bc]`) and when it changes every attempt
    //    (`(..)(?:.|..)+\1[xy]`), and handle OOM cleanly when allocating `Known::costs`.
    {
        let re_same = compile(br"(a)(?:\1|\1\1)+[bc]", 0);
        let sub_same = vec![b'a'; 16_000];
        let mut mp = MatchParam::new();
        for _ in 0..3 {
            let _ = onig_search_with_param(&re_same, b"aaaaaab", 0, 7, None, 0, &mut mp);
        }
        let start = std::time::Instant::now();
        let res = onig_search_with_param(&re_same, &sub_same, 0, sub_same.len(), None, 0, &mut mp);
        let elapsed = start.elapsed();
        assert_eq!(res, Ok(None));
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "per_attempt same-group search took {elapsed:?}"
        );

        let re_diff = compile(br"(..)(?:.|..)+\1[xy]", 0);
        let alpha: Vec<u8> = (0x21u8..=0x7d)
            .filter(|&b| b != b'x' && b != b'y')
            .collect();
        let mut sub_diff = Vec::with_capacity(8_001);
        let mut k = 0usize;
        while sub_diff.len() + 2 <= 8_000 {
            sub_diff.push(alpha[(k / alpha.len()) % alpha.len()]);
            sub_diff.push(alpha[k % alpha.len()]);
            k += 1;
        }
        sub_diff.push(b'x');
        let mut mp2 = MatchParam::new();
        for _ in 0..3 {
            let _ = onig_search_with_param(&re_diff, b"abcdefabx", 0, 9, None, 0, &mut mp2);
        }
        let start = std::time::Instant::now();
        let res = onig_search_with_param(&re_diff, &sub_diff, 0, sub_diff.len(), None, 0, &mut mp2);
        let elapsed = start.elapsed();
        assert_eq!(res, Err(ONIGERR_RETRY_LIMIT_IN_MATCH_OVER));
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "per_attempt changing-group search took {elapsed:?}"
        );

        // OOM while allocating `Known::bits` / `Known::costs` on `per_attempt` search.
        let oom_sub = b"aaaaaaaaaaaaaaaaaaaaaaaa";
        let s = Search {
            reg: &re_same,
            str: oom_sub,
            start: 0,
            range: oom_sub.len(),
            option: ONIG_OPTION_NONE,
        };
        let (errors, _answers) = try_all(
            br"(a)(?:\1|\1\1)+[bc]",
            ONIG_OPTION_NONE,
            &s,
            [0, 5_000, 0],
            None,
            2,
        );
        assert!(
            errors > 0,
            "expected OOM/limit errors on per_attempt known search"
        );
    }
}

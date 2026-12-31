//! What a search does when memory runs out: C returns `ONIGERR_MEMORY`, and so does this, or it finds
//! what it finds with memory. It never aborts, and the next search is as good as any.
//!
//! The allocator of this program refuses what it is told to, in the thread that asks for it.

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
/// one, has used the same buffers, and the pattern has been `used` so often: the light matcher does not
/// come before the second time. Returns how many have come to an error, and how many have not.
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
    let (all, kept) = (spans(&region), mp.kept());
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
            } else {
                answers += 1;
                assert_eq!(r, found, "{}", what());
                assert_eq!(spans(&region), all, "{}", what());
                assert_eq!(mp.kept(), kept, "{}", what());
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
    assert!(errors > 1000 && answers > 1000, "{errors} {answers}");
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
                        assert_eq!(e.message.is_empty(), refused == usize::MAX);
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

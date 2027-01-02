//! Prints what the port's `onig_search_with_param` finds for each line on stdin, in the form of
//! tools/c/search_dump.c.

use std::fmt::Write as _;
use std::io::{BufRead, Write};

use oniguruma_rs::compile::{onig_new, Regex};
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::exec::*;
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;

fn unhex(h: &str) -> Vec<u8> {
    if h == "-" {
        return Vec::new();
    }
    (0..h.len() / 2)
        .map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn code(r: Result<Option<usize>, i32>) -> i64 {
    match r {
        Ok(Some(at)) => at as i64,
        Ok(None) => -1,
        Err(e) => i64::from(e),
    }
}

#[allow(clippy::too_many_arguments)]
fn with_region(
    out: &mut String,
    reg: &Regex,
    region: &mut Region,
    s: &[u8],
    start: usize,
    range: usize,
    option: u32,
    mp: &mut MatchParam,
) {
    let r = code(onig_search_with_param(
        reg,
        s,
        start,
        range,
        Some(region),
        option,
        mp,
    ));
    if r >= 0 {
        write!(out, " {r}=").unwrap();
        for i in 0..region.num_regs() {
            write!(out, "{},{};", region.beg[i], region.end[i]).unwrap();
        }
        for e in reg.names() {
            let n = onig_name_to_backref_number(reg, &e.name, Some(region)).unwrap();
            write!(out, "!{n}").unwrap();
        }
    } else {
        write!(out, " {r}").unwrap();
        if r == -1 {
            for i in 0..region.num_regs() {
                if region.beg[i] != -1 || region.end[i] != -1 {
                    write!(out, "?{i}").unwrap();
                }
            }
        }
    }
}

/// What the search has left for the next one with the same parameter.
fn state(out: &mut String, mp: &MatchParam) {
    match mp.kept() {
        Some((n, ptr_num)) => write!(out, "#{n},{ptr_num}").unwrap(),
        None => out.push_str("#-"),
    }
}

#[allow(clippy::too_many_arguments)]
fn one(
    out: &mut String,
    reg: &Regex,
    region: &mut Region,
    s: &[u8],
    start: usize,
    range: usize,
    option: u32,
    mp: &mut MatchParam,
    show_state: bool,
) {
    with_region(out, reg, region, s, start, range, option, mp);
    if show_state {
        state(out, mp);
    }

    // jq's test mode: no region
    let r = code(onig_search_with_param(
        reg, s, start, range, None, option, mp,
    ));
    write!(out, "/{r}").unwrap();
    if show_state {
        state(out, mp);
    }

    // the port may go another way when it has searched before with the same parameter
    out.push('/');
    with_region(out, reg, region, s, start, range, option, mp);
    if show_state {
        state(out, mp);
    }
}

fn main() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    let mut region = Region::new();
    let shared = std::env::args().any(|a| a == "shared");
    let show_state = std::env::args().any(|a| a == "state");
    let primed = std::env::args().any(|a| a == "primed");
    let full = std::env::args().any(|a| a == "full");
    let mut mp = MatchParam::new();
    for (n, line) in stdin.lock().lines().enumerate() {
        let line = line.unwrap();
        let f: Vec<&str> = line.split(' ').collect();
        let enc = if f[0] == "ascii" {
            Encoding::Ascii
        } else {
            Encoding::Utf8
        };
        let num = |i: usize| f[i].parse::<u64>().unwrap();
        let pattern = unhex(f[7]);
        let subject = unhex(f[8]);
        let Ok(reg) = onig_new(&pattern, num(1) as u32, enc, &ONIG_SYNTAX_PERL_NG, 0) else {
            writeln!(stdout, "E").unwrap();
            continue;
        };
        let set_limits = |mp: &mut MatchParam| {
            mp.retry_limit_in_match = num(3);
            mp.retry_limit_in_search = num(4);
            mp.match_stack_limit = num(5) as u32;
            if full {
                mp.force_full();
            }
        };
        // a pattern with as many groups, that makes attempts and so leaves a stack for them
        let primer = primed.then(|| {
            let pattern = [&b"(?:"[..], &pattern[..], &b")|(?:a|[bc]d)*"[..]].concat();
            onig_new(&pattern, num(1) as u32, enc, &ONIG_SYNTAX_PERL_NG, 0)
        });
        let new_param = || {
            let mut mp = MatchParam::new();
            if let Some(Ok(primer)) = &primer {
                mp.retry_limit_in_match = 100_000;
                mp.retry_limit_in_search = 0;
                mp.match_stack_limit = 0;
                let _ = onig_search_with_param(primer, b"aaaaaa", 0, 6, None, 0, &mut mp);
            }
            set_limits(&mut mp);
            mp
        };
        if shared {
            set_limits(&mut mp);
        } else {
            mp = new_param();
        }
        let mode = num(6);
        if show_state && n % 4 != 0 {
            // the port looks closer at a pattern once it has been used, which leaves nothing in
            // another parameter
            let mut other = MatchParam::new();
            other.retry_limit_in_match = num(3);
            other.match_stack_limit = num(5) as u32;
            for _ in 0..2 {
                let len = subject.len();
                let _ = onig_search_with_param(&reg, &subject, 0, len, None, 0, &mut other);
            }
        }

        let len = subject.len();
        let step = if len <= 48 { 1 } else { len / 16 };
        let mut out = String::from("R");
        let mut start = 0;
        while start <= len + 1 {
            let range = match mode {
                _ if start > len => len,
                1 => start,
                2 => 0,
                3 => (start + len) / 2,
                _ => len,
            };
            if show_state && !shared {
                mp = new_param();
            }
            one(
                &mut out,
                &reg,
                &mut region,
                &subject,
                start,
                range,
                num(2) as u32,
                &mut mp,
                show_state,
            );
            start += if start >= len { 1 } else { step };
        }
        writeln!(stdout, "{out}").unwrap();
        stdout.flush().unwrap();
    }
}

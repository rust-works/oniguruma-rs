//! The port against the answers of the C library in `golden.txt`, through the public API: errors with
//! their messages, the names of groups, and the spans of a search from every start. It is what can
//! be compared where there is no C compiler; `tools/` has the comparisons with many more patterns.

use std::fmt::Write as _;

use oniguruma_rs::{Regex, Scratch};

const RETRY_LIMIT: u64 = 10_000;

fn unhex(h: &str) -> Vec<u8> {
    if h == "-" {
        return Vec::new();
    }
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(out: &mut String, s: &[u8]) {
    for b in s {
        write!(out, "{b:02x}").unwrap();
    }
}

fn answer(options: u32, depth: u32, pattern: &[u8], subject: &[u8]) -> String {
    let mut out = String::new();
    let re = match Regex::with_parse_depth_limit(pattern, options, depth) {
        Ok(re) => re,
        Err(e) => {
            write!(out, "E{}:", e.code).unwrap();
            hex(&mut out, &e.message());
            return out;
        }
    };
    write!(out, "N{}", re.captures_len()).unwrap();
    for (name, groups) in re.names() {
        out.push('!');
        hex(&mut out, name);
        for (i, g) in groups.iter().enumerate() {
            write!(out, "{}{g}", if i == 0 { ':' } else { ',' }).unwrap();
        }
    }
    let mut scratch = Scratch::new();
    scratch.set_retry_limit_in_match(RETRY_LIMIT);
    for start in 0..=subject.len() {
        out.push(' ');
        let found = re.search_in(&mut scratch, subject, start);
        assert_eq!(re.matches_in(&mut scratch, subject, start), found);
        match found {
            Ok(false) => out.push_str("-1"),
            Err(e) => write!(out, "{}", e.code).unwrap(),
            Ok(true) => {
                for i in 0..scratch.len() {
                    match scratch.span(i) {
                        Some((b, e)) => write!(out, "{b},{e};").unwrap(),
                        None => out.push_str("-1,-1;"),
                    }
                }
            }
        }
    }
    out
}

#[test]
#[cfg_attr(miri, ignore = "thousands of patterns")]
fn the_answers_are_those_of_the_c_library() {
    let mut wrong = Vec::new();
    let mut n = 0;
    for line in include_str!("golden.txt").lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut f = line.splitn(5, ' ');
        let mut next = || f.next().expect("five fields");
        let (options, depth) = (next().parse().unwrap(), next().parse().unwrap());
        let (pattern, subject) = (unhex(next()), unhex(next()));
        let (want, got) = (next(), answer(options, depth, &pattern, &subject));
        n += 1;
        if got != want {
            wrong.push(format!(
                "options {options}, depth {depth}, {:?} on {:?}\n  C    {want}\n  port {got}",
                String::from_utf8_lossy(&pattern),
                String::from_utf8_lossy(&subject)
            ));
        }
    }
    assert!(n > 5000, "only {n} cases");
    assert!(
        wrong.is_empty(),
        "{} of {n} differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(10)].join("\n")
    );
}

//! One workload of tools/bench.py with the port: `bench <pattern> <options> <file> <mode>
//! <seconds>`, or a number of passes, negated. Prints the nanoseconds of one pass and a checksum of what it found.

use std::hint::black_box;
use std::time::Instant;

use oniguruma_rs::{Regex, Scratch};

/// jq's loop over all the matches of one subject.
fn scan(re: &Regex, s: &[u8], scratch: &mut Scratch, err: &mut i32) -> i64 {
    let mut n = 0;
    let mut start = 0;
    while start <= s.len() {
        match re.search_in(scratch, s, start) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                *err = e.code;
                return n - 1_000_000 * i64::from(e.code);
            }
        }
        let (b, e) = scratch.span(0).unwrap();
        n += 1 + e as i64;
        start = if e == b { e + 1 } else { e };
    }
    n
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let pattern = args[1].as_bytes();
    let options: u32 = args[2].parse().unwrap();
    let data = std::fs::read(&args[3]).unwrap();
    let mode = args[4].as_str();
    let seconds: f64 = args[5].parse().unwrap();
    let re = Regex::new(pattern, options).unwrap();
    let lines: Vec<&[u8]> = data
        .split_inclusive(|&c| c == b'\n')
        .map(|l| l.strip_suffix(b"\n").unwrap_or(l))
        .collect();
    let mut scratch = Scratch::new();

    let t0 = Instant::now();
    let mut passes = 0u64;
    let mut n;
    let mut err;
    loop {
        err = 0;
        n = match mode {
            "c" => Regex::new(black_box(pattern), options)
                .unwrap()
                .captures_len() as i64,
            "w" => scan(&re, black_box(&data), &mut scratch, &mut err),
            _ => lines
                .iter()
                .map(|l| scan(&re, black_box(l), &mut scratch, &mut err))
                .sum(),
        };
        passes += 1;
        let done = if seconds < 0.0 {
            passes as f64 >= -seconds
        } else {
            t0.elapsed().as_secs_f64() >= seconds
        };
        if done {
            break;
        }
    }
    println!(
        "{:.1} {n} {err}",
        t0.elapsed().as_secs_f64() * 1e9 / passes as f64
    );
}

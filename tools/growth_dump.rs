//! What the searches of tools/growth_diff.py cost with the port: for each line on stdin of options,
//! retry limit, pattern and texts of growing length, all but the first two in hexadecimal, for each text the
//! result, the instructions of the first pass with a new `Scratch`, and those of a later one, for which the port
//! can go another way. For the texts after one that takes long there is a "+", as they are left out.

use std::hint::black_box;
use std::io::{BufRead, Write};
use std::time::Instant;

use oniguruma_rs::{Regex, Scratch};

/// As many nanoseconds are long.
const LONG: u128 = 100_000_000;

/// The instructions of this process so far, or its nanoseconds where they are not to be had.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // for a call of the system
fn now() -> u64 {
    extern "C" {
        fn getpid() -> i32;
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    /// `RUSAGE_INFO_V4`, whose size this is in words, and where `ri_instructions` is in it.
    const FLAVOR: i32 = 4;
    const WORDS: usize = 37;
    const INSTRUCTIONS: usize = 31;
    let mut info = [0u64; WORDS + 27];
    // SAFETY: the buffer is larger than what this flavor fills in.
    let r = unsafe { proc_pid_rusage(getpid(), FLAVOR, info.as_mut_ptr()) };
    assert_eq!(r, 0);
    info[INSTRUCTIONS]
}

#[cfg(not(target_os = "macos"))]
fn now() -> u64 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len() / 2)
        .map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// As in tools/bench.rs.
fn scan(re: &Regex, s: &[u8], scratch: &mut Scratch) -> i64 {
    let mut n = 0;
    let mut start = 0;
    while start <= s.len() {
        match re.search_in(scratch, s, start) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => return n - 1_000_000 * i64::from(e.code),
        }
        let (b, e) = scratch.span(0).unwrap();
        n += 1 + e as i64;
        start = if e == b { e + 1 } else { e };
    }
    n
}

fn main() {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut f = line.split(' ');
        let options: u32 = f.next().unwrap().parse().unwrap();
        let limit: u64 = f.next().unwrap().parse().unwrap();
        let Ok(re) = Regex::new(&unhex(f.next().unwrap()), options) else {
            writeln!(out, "E").unwrap();
            continue;
        };
        let mut is_long = false;
        for text in f {
            if is_long {
                write!(out, "+ ").unwrap();
                continue;
            }
            let text = unhex(text);
            let mut scratch = Scratch::new();
            scratch.set_retry_limit_in_match(limit);
            let start = Instant::now();
            let (mut n, mut first, mut later) = (0, 0, u64::MAX);
            for i in 0..3 {
                let from = now();
                n = scan(&re, black_box(&text), &mut scratch);
                let used = now() - from;
                if i == 0 {
                    first = used;
                } else {
                    later = later.min(used);
                }
                // the second one in any case, as it can take much less, or more
                if i > 0 && start.elapsed().as_nanos() > LONG {
                    break;
                }
            }
            write!(out, "{n}:{first}:{later} ").unwrap();
            is_long = start.elapsed().as_nanos() > LONG;
        }
        writeln!(out).unwrap();
        out.flush().unwrap();
    }
}

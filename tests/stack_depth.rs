//! Parsing and compiling at the deepest nesting a parse depth limit of 1024 allows must fit
//! in a 2 MiB thread, in debug and release builds.

use oniguruma_rs::compile::onig_new;
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;

const DEPTH_LIMIT: u32 = 1024;
/// `ONIGERR_PARSE_DEPTH_LIMIT_OVER`.
const DEPTH_OVER: i32 = -16;

fn compile(pattern: &str, options: u32) -> Result<(), i32> {
    onig_new(
        pattern.as_bytes(),
        options,
        Encoding::Utf8,
        &ONIG_SYNTAX_PERL_NG,
        DEPTH_LIMIT,
    )
    .map(drop)
    .map_err(|e| e.code)
}

/// Compiles `shape(n)` for the largest `n` within the depth limit, on a 2 MiB thread.
fn deepest(name: &str, shape: impl Fn(usize) -> String + Send + 'static) {
    let name = name.to_string();
    std::thread::Builder::new()
        .name(name.clone())
        .stack_size(2 << 20)
        .spawn(move || {
            for options in [0, 1] {
                let mut n = 1100;
                let r = loop {
                    match compile(&shape(n), options) {
                        Err(DEPTH_OVER) => n -= 1,
                        r => break r,
                    }
                };
                eprintln!("{name}: {n} levels: {r:?}");
                assert!(n >= 200, "{name}: only {n} levels");
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

fn nest(open: &str, body: &str, close: &str, n: usize) -> String {
    format!("{}{body}{}", open.repeat(n), close.repeat(n))
}

#[test]
fn nested_groups() {
    for (name, open, close) in [
        ("capture", "(", ")"),
        ("capture-quantified", "(a", "b)*"),
        ("capture-alt", "(a|b", ")"),
        ("group", "(?:", ")"),
        ("group-quantified", "(?:a", "b)*"),
        ("group-repeat", "(?:a", "b){2,30}"),
        ("group-alt", "(?:a|b", "c)+?"),
        ("named", "(?<n>", ")"),
        ("atomic", "(?>x", "y)"),
        ("look-ahead", "(?=a", ")"),
        ("look-ahead-not", "(?!a", ")"),
        ("look-behind", "(?<=a", ")"),
        ("look-behind-not", "(?<!a", ")"),
        ("option", "(?i:a", ")"),
        ("option-unnamed", "(?-i)(?:a", ")"),
        ("absent", "(?~", ")"),
    ] {
        deepest(name, move |n| nest(open, "a", close, n));
    }
}

#[test]
fn nested_conditionals() {
    deepest("if-then", |n| {
        format!("(a){}", nest("(?(1)b", "c", "|d)", n))
    });
    deepest("if-condition", |n| nest("(?((?=", "a", "))b|c)", n));
}

#[test]
fn nested_classes() {
    deepest("class", |n| nest("[", "a", "]", n));
    deepest("class-and", |n| nest("[a-z&&", "a", "]", n));
    deepest("class-negated", |n| nest("[^b", "a", "]", n));
}

#[test]
fn stacked_quantifiers() {
    for q in ["*", "+", "?", "{2,3}", "*+", "++", "{1,2}?", "{2}"] {
        deepest(q, move |n| format!("a{}", q.repeat(n)));
        deepest(q, move |n| format!("(a){}b\\1", q.repeat(n)));
    }
}

/// Chains through calls and back references recurse once per link, whatever the parse depth;
/// C does the same. This pins a length that fits.
#[test]
fn chains_through_references() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let n = 100;
            let mut p = String::new();
            for i in 0..n {
                p += &format!("(?<g{i}>a\\g<g{}>?)", i + 1);
            }
            p += &format!("(?<g{n}>b)");
            compile(&p, 0).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}
